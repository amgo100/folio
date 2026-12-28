//! Sections (SPEC §11.2, §7.1, §7.8): page masters as Word sections.
//!
//! - Each master the document's blocks are on is a section with the
//!   master's page size, orientation and margins. A block with
//!   `break-before: page(name)` starts a section of master `name` on the
//!   next page, and the content after it a section of the master before,
//!   as Folio's pages follow the leaf they start at; consecutive blocks
//!   that ask for the same master share one. `break-before: odd-page` and
//!   `even-page` start a section on the next odd or even page, as only a
//!   section can in Word.
//! - Each section's headers and footers are its master's `page header`
//!   and `page footer`: `page-number()` a `PAGE` field, `page-count()` a
//!   `NUMPAGES` or `SECTIONPAGES` field ([`numbers`]), and the running
//!   marks `first-mark(x)` and `last-mark(x)` `STYLEREF` fields where the
//!   paragraphs of the marks of `x` have a Word style of their own, which
//!   Word's search of the page for the style's first or last paragraph,
//!   else the last before the page, matches; each field's cached result
//!   is the first mark's text, its formulas as their readings. The first
//!   section's first page has its own (`titlePg`) where `page:first`
//!   gives it other ones, and even pages theirs (`evenAndOddHeaders`)
//!   where the document is two-sided or `page:left` gives them other
//!   ones; a two-sided document mirrors its margins (`mirrorMargins`).
//!
//! What Word cannot express is left out and listed in the export report:
//! a first or left-hand page's own size and margins (a section's pages
//! share them), the `blank` master's `content` and padding to
//! `page-count-multiple`, and a running mark no style picks out.
//! A component's page furniture (`turn-over()`) is an `IF` field in an
//! easy-to-edit document where its text depends on the class of the page
//! alone ([`by_class`], D-1027-1), and is else left out with a warning.

use std::collections::HashMap;

use ecow::{EcoString, eco_format};
use folio_component::{Abs, Location, PageView, Value};
use folio_core::layout::{Extend, Page, PageMaster, Pages, Region};
use folio_core::pipeline::resolve_counters;
use folio_core::resolve::PagePattern;
use folio_core::style::{
    ColumnProps, ComputedStyle, FurnitureParts, MasterStyle, Properties, Styled,
};
use folio_core::text::{TextBlock, TextFlow};
use folio_ooxml::docx::drawing::Anchored;
use folio_ooxml::docx::fields::{NESTED_END, NESTED_START, nested, quoted};
use folio_ooxml::docx::tables::LineStyle;
use folio_ooxml::docx::{
    Block, Border, BuiltinStyle, Columns, Field, FrameSide, HeaderStops, Inline, PageNumberFormat,
    PageNumbering, PageSetup, Paragraph, ParagraphFormat, ParagraphStyle, Run, RunFormat, Section,
    SectionStart,
};
use folio_ooxml::omml::PositionTab;
use folio_ooxml::provenance::ProvenanceId;
use folio_ooxml::report::DirectReason;
use folio_ooxml::theme::Rgb;

use super::body::{Draft, Item};
use super::styles::{self, Signature, StyleSource, twips};
use super::{Cx, warn_unsupported};

/// The page of the document's own master: its size and margins.
pub(super) fn page_setup(styled: &Styled) -> PageSetup {
    let props = &*styled.properties;
    let style = styled.master(None, false, false);
    setup(&PageMaster::of(&style.page, props), style, styled)
}

/// The page of a master: its size and margins, with its header and footer
/// centred in the top and bottom margins, as Folio sets them, for a line
/// of their text.
fn setup(master: &PageMaster, style: &MasterStyle, styled: &Styled) -> PageSetup {
    let props = &*styled.properties;
    let body = master.body;
    let size = master.size;
    let bottom = size.height - body.origin.y - body.size.height;
    // Word's pages are 1 to 22 inches a side.
    let side = |pt: Abs| twips(pt).clamp(1_440, 31_680);
    let (top, bottom) = (twips(body.origin.y), twips(bottom));
    // A line is about 1.2 times its font's size.
    let line = |part: &ComputedStyle| match part.value(props, props.builtin("font-size")) {
        Some(Value::Length(size)) => twips(*size * 1.2),
        _ => 240,
    };
    let centred = |margin: u32, part: &ComputedStyle| margin.saturating_sub(line(part)) / 2;
    PageSetup {
        width: side(size.width),
        height: side(size.height),
        top,
        right: twips(master.far),
        bottom,
        left: twips(body.origin.x),
        header: centred(top, &style.header),
        footer: centred(bottom, &style.footer),
    }
}

/// What the walk of the body records for sections: where masters change
/// and which blocks may set running marks.
#[derive(Debug)]
pub(super) struct Tracker<'a> {
    /// The styled document, whose masters give the page of the blocks
    /// being written.
    styled: &'a Styled,
    /// The width its own master's body is measured by ([`body_width`]).
    body: Abs,
    /// The named masters of the blocks being written, outermost first.
    stack: Vec<EcoString>,
    /// Whether layout sets the columns of the page as one column
    /// (D-1344-3), for the document's own master and then each of `stack`.
    one: Vec<bool>,
    /// The blocks of the body whose page is the document's own master's,
    /// each with whether layout sets the columns there as one ([`begin`]).
    runs: HashMap<Location, bool>,
    /// From the draft at each index on, the width layout sets its blocks in
    /// ([`body_at`]); the document's own before the first.
    bodies: Vec<(usize, Abs)>,
    /// The column sets and spanning blocks being written, outermost
    /// first: each the columns of the blocks inside it (`None` for one
    /// column) and the width outside it, which it gives back.
    sets: Vec<(Option<Columns>, Abs)>,
    /// Where the master, the columns or the start of a section change.
    changes: Vec<Change>,
    /// The blocks of the body, each with the draft it starts at.
    blocks: Vec<(usize, Location)>,
    /// The drafts after the column sets that are filled in order.
    in_order: Vec<usize>,
    /// The blocks that may set running marks, with the draft of their
    /// first paragraph of text.
    marks: Vec<(&'a TextBlock, usize)>,
    /// The index in the body of each draft's first block.
    pub(super) block_of: Vec<usize>,
}

impl<'a> Tracker<'a> {
    /// A tracker of the blocks of a styled document.
    pub(super) fn new(styled: &'a Styled) -> Self {
        Self {
            styled,
            body: body_width(styled),
            stack: Vec::new(),
            one: vec![false],
            runs: HashMap::new(),
            bodies: Vec::new(),
            sets: Vec::new(),
            changes: Vec::new(),
            blocks: Vec::new(),
            in_order: Vec::new(),
            marks: Vec::new(),
            block_of: Vec::new(),
        }
    }

    /// The drafts that the sections noted so far start at.
    pub(super) fn starts(&self) -> impl Iterator<Item = usize> {
        self.changes.iter().map(|change| change.from)
    }
}

/// From the draft at `from` on: the master (`None` for the document's
/// own), whether a section starts there on an odd or even page, and the
/// columns of a column set or spanning block (`None` for the master's
/// own).
#[derive(Debug, Clone)]
struct Change {
    from: usize,
    master: Option<EcoString>,
    start: Option<SectionStart>,
    set: Option<Option<Columns>>,
}

/// Makes the page of the master the blocks being written are on the one
/// their content is measured by: its width between the margins, or a
/// column's where its page sets the body in columns.
fn use_master(cx: &mut Cx<'_>) {
    let styled = cx.sections.styled;
    let name = cx.sections.stack.last().map(EcoString::as_str);
    let style = styled.master(name, false, false);
    let master = page_master(cx);
    cx.page = setup(&master, style, styled);
    let columns = own_columns(cx);
    cx.width = column_width(master.body.size.width, columns);
    super::grid::master(cx, master.grid.map(|g| g.step));
}

/// The master of the page the blocks being written are on.
pub(super) fn page_master(cx: &Cx<'_>) -> PageMaster {
    let styled = cx.sections.styled;
    let name = cx.sections.stack.last().map(EcoString::as_str);
    PageMaster::of(&styled.master(name, false, false).page, &styled.properties)
}

/// Notes that layout sets the blocks written from now on in lines of a body
/// `width` wide ([`body_at`]).
fn note_body(cx: &mut Cx<'_>, width: Abs) {
    cx.sections.bodies.push((cx.drafts.len(), width));
}

/// The width that stands for the body's in the layout of the draft at
/// `index` (D-1943-1): that of the body of the master it is on, or of a
/// column where that page or a set around it has columns.
pub(super) fn body_at(cx: &Cx<'_>, index: usize) -> Abs {
    let bodies = &cx.sections.bodies;
    let at = bodies.partition_point(|(from, _)| *from <= index);
    match at.checked_sub(1) {
        Some(at) => bodies[at].1,
        None => cx.sections.body,
    }
}

/// The width of the body of the document's own master.
fn own_body(styled: &Styled) -> Abs {
    let page = &styled.master(None, false, false).page;
    PageMaster::of(page, &styled.properties).body.size.width
}

/// Whether the body of the master the blocks being written are on is as
/// wide as that of the document's own, by which layout's build-wide lines
/// are broken.
pub(super) fn on_own_width(cx: &Cx<'_>) -> bool {
    let styled = cx.sections.styled;
    let width = |name| {
        let page = &styled.master(name, false, false).page;
        PageMaster::of(page, &styled.properties).body.size.width
    };
    let name = cx.sections.stack.last().map(EcoString::as_str);
    name.is_none() || (width(name).to_pt() - width(None).to_pt()).abs() < 0.01
}

/// The width the blocks of the body are measured by on the document's own
/// master: its body's, or a column's where it sets the body in columns.
pub(super) fn body_width(styled: &Styled) -> Abs {
    column_width(own_body(styled), page_columns(styled, None))
}

/// The columns a block or page of `style` sets its content in (SPEC
/// §13.2), by the Office column mappings of the layout containers in use
/// (`OfficeColumns`, #1558): `None` for one column. A gap that is not a
/// length is the style's font size.
pub(crate) fn columns_of(props: &Properties, style: &ComputedStyle) -> Option<Columns> {
    column_set(props, style).map(|(columns, _)| columns)
}

/// The columns a style sets its content in, with the mapping that sets
/// them.
pub(super) fn column_set<'p>(
    props: &'p Properties,
    style: &ComputedStyle,
) -> Option<(Columns, &'p ColumnProps)> {
    props.office_columns().iter().find_map(|mapping| {
        let count = match style.value(props, mapping.count)? {
            Value::Int(n) => (*n).clamp(1, 32) as u32,
            _ => return None,
        };
        if count < 2 {
            return None;
        }
        let gap = match mapping.gap.and_then(|gap| style.value(props, gap)) {
            Some(Value::Length(gap)) => *gap,
            _ => match style.value(props, props.builtin("font-size")) {
                Some(Value::Length(size)) => *size,
                _ => Abs::pt(10.0),
            },
        };
        let separator = !matches!(
            mapping.rule.and_then(|rule| style.value(props, rule)),
            None | Some(Value::None)
        );
        let columns = Columns {
            count,
            space: twips(gap.max(Abs::zero())),
            separator,
        };
        Some((columns, mapping))
    })
}

/// Whether a block of `style` spans the columns it stands in: its
/// mapping's spanning property is `all` (SPEC §13.2, #1558).
pub(crate) fn spans_columns(props: &Properties, style: &ComputedStyle) -> bool {
    props.office_columns().iter().any(|mapping| {
        matches!(
            mapping.span.and_then(|span| style.value(props, span)),
            Some(Value::Keyword(k)) if k.as_str() == "all"
        )
    })
}

/// Whether a column set of `style` fills its columns in order, each to its
/// foot, rather than evenly (SPEC §13.2).
pub(crate) fn fills_in_order(props: &Properties, style: &ComputedStyle) -> bool {
    column_set(props, style)
        .and_then(|(_, mapping)| mapping.in_order.as_ref())
        .is_some_and(|(property, keyword)| is_keyword(props, style, *property, keyword))
}

/// Whether a property of `style` has the value `keyword` names.
fn is_keyword(
    props: &Properties,
    style: &ComputedStyle,
    property: folio_core::style::PropId,
    keyword: &folio_component::Name,
) -> bool {
    match style.value(props, property) {
        Some(Value::Keyword(k)) => k == keyword,
        Some(Value::Auto) => keyword.as_str() == "auto",
        _ => false,
    }
}

/// The properties of a column set's style that its mapping says the Office
/// writers cannot express, by their names (#1558).
fn unexpressed<'p>(
    props: &'p Properties,
    mapping: &ColumnProps,
    style: &ComputedStyle,
) -> Vec<&'p str> {
    mapping
        .unexpressed
        .iter()
        .filter(|(property, keyword)| is_keyword(props, style, *property, keyword))
        .map(|(property, _)| props.get(*property).name.name.as_str())
        .collect()
}

/// The columns the page of master `name` sets the body in (#1128).
fn page_columns(styled: &Styled, name: Option<&str>) -> Option<Columns> {
    columns_of(&styled.properties, &styled.master(name, false, false).page)
}

/// The columns the page of the blocks being written now sets the body in:
/// one where layout sets them as one (D-1344-3).
fn own_columns(cx: &Cx<'_>) -> Option<Columns> {
    match cx.sections.one.last() {
        Some(true) => None,
        _ => page_columns(
            cx.sections.styled,
            cx.sections.stack.last().map(EcoString::as_str),
        ),
    }
}

/// The columns of the set or spanning block the blocks written now are in,
/// as a [`Change`] holds them, or the one column of a page whose columns
/// layout sets as one.
fn set_now(cx: &Cx<'_>) -> Option<Option<Columns>> {
    match cx.sections.sets.last() {
        Some((columns, _)) => Some(*columns),
        None => (cx.sections.one.last() == Some(&true)).then_some(None),
    }
}

/// The master a block that breaks to a named master's page names.
fn named<'v>(props: &'v Properties, block: &'v TextBlock) -> Option<&'v str> {
    match block.style.value(props, props.builtin("break-before")) {
        Some(Value::Call(name, args)) if name.as_str() == "page" => match args.first() {
            Some(Value::Keyword(master)) => Some(master.as_str()),
            _ => None,
        },
        _ => None,
    }
}

/// Finds, before the body is written from its `root`, which of its blocks
/// stand in columns of the document's own page that layout sets as one
/// (D-1344-3): layout makes a set of each run of them between two blocks
/// that start another master's pages.
pub(super) fn begin(cx: &mut Cx<'_>, root: &TextBlock) {
    if page_columns(cx.sections.styled, None).is_none() {
        return;
    }
    // The blocks of a document's one section are the body's.
    let body = match root.children.as_slice() {
        [TextFlow::Block(b)]
            if b.element.namespace.is_none() && b.element.name.as_str() == "section" =>
        {
            b
        }
        _ => root,
    };
    let blocks: Vec<&TextBlock> = (body.children.iter())
        .filter_map(|child| match child {
            TextFlow::Block(b) => Some(b),
            TextFlow::Paragraph(_) => None,
        })
        .collect();
    // That section's own columns stand in place of the page's.
    let whole = column_set(cx.props, &body.style).is_some() && cx.one_column.set(body);
    for run in blocks.split(|b| named(cx.props, b).is_some()) {
        let one = whole || run.iter().any(|b| cx.one_column.paged(b.location));
        cx.sections
            .runs
            .extend(run.iter().map(|b| (b.location, one)));
    }
    // The boxes around the first run are as wide as its one column too.
    let first = blocks
        .first()
        .and_then(|b| cx.sections.runs.get(&b.location));
    if first == Some(&true) {
        cx.sections.one = vec![true];
        use_master(cx);
        note_body(cx, cx.width);
        cx.sections.changes.push(Change {
            from: cx.drafts.len(),
            master: None,
            start: None,
            set: set_now(cx),
        });
    }
}

/// The width of one of `columns` across `width`.
fn column_width(width: Abs, columns: Option<Columns>) -> Abs {
    match columns {
        Some(c) => {
            let gaps = Abs::pt(f64::from(c.space) / 20.0) * f64::from(c.count - 1);
            ((width - gaps) / f64::from(c.count)).max(Abs::zero())
        }
        None => width,
    }
}

/// The columns the blocks being written now are in: the innermost set's
/// or spanning block's, else the master's page's.
pub(super) fn current_columns(cx: &Cx<'_>) -> Option<Columns> {
    match cx.sections.sets.last() {
        Some((columns, _)) => *columns,
        None => own_columns(cx),
    }
}

/// The columns `block` opens, with the mapping that sets them: none where
/// layout sets them as one (D-1344-3).
pub(super) fn opens<'a>(cx: &Cx<'a>, block: &TextBlock) -> Option<(Columns, &'a ColumnProps)> {
    column_set(cx.props, &block.style).filter(|_| !cx.one_column.set(block))
}

/// Whether the innermost column set around `block`, itself left out where it
/// is already open, is one that layout sets as one column.
fn in_one(cx: &Cx<'_>, block: &TextBlock) -> bool {
    let own = (cx.enclosing.iter()).position(|b| std::ptr::eq(*b, block));
    (cx.enclosing[..own.unwrap_or(cx.enclosing.len())]
        .iter()
        .rev())
    .find(|b| column_set(cx.props, &b.style).is_some())
    .is_some_and(|b| cx.one_column.set(b))
}

/// Whether `block` spans the columns it stands in: in a set of one column
/// there are none to span.
pub(super) fn spans(cx: &Cx<'_>, block: &TextBlock) -> bool {
    spans_columns(cx.props, &block.style) && !in_one(cx, block)
}

/// The block that opened the column set the blocks written now are in, or
/// `None` where a page's columns hold them.
pub(super) fn set_block<'a>(cx: &Cx<'a>) -> Option<&'a TextBlock> {
    cx.sections.sets.last()?;
    (cx.enclosing.iter().rev().copied()).find(|b| opens(cx, b).is_some())
}

/// What [`enter`] did, for [`leave`].
pub(super) struct Entered {
    named: bool,
    from: usize,
    /// Whether it opened a column set or a spanning block.
    set: bool,
    /// The width layout sets the blocks after it in ([`body_at`]).
    outer: Option<Abs>,
}

impl Entered {
    /// Whether the block opened a column set, or spans one.
    pub(super) fn opened(&self) -> bool {
        self.set
    }

    /// Of a run-in element, whose text starts at the draft `from`: it sets
    /// its marks when it ends, and its line starts any section
    /// ([`starts_line`]).
    pub(super) fn at(from: usize) -> Self {
        Self {
            named: false,
            from,
            set: false,
            outer: None,
        }
    }
}

/// Notes a block that starts: the master it asks for, a page it starts
/// on, and where its drafts begin.
pub(super) fn enter(cx: &mut Cx<'_>, block: &TextBlock) -> Entered {
    let props = cx.props;
    let from = cx.drafts.len();
    if !cx.note_style {
        cx.sections.blocks.push((from, block.location));
    }
    let mut named = false;
    let mut start = None;
    let mut turned = false;
    if let Some(&one) = cx.sections.runs.get(&block.location)
        && cx.sections.one != [one]
        && cx.sections.stack.is_empty()
    {
        cx.sections.one = vec![one];
        turned = true;
        use_master(cx);
        note_body(cx, cx.width);
    }
    let outer = body_at(cx, from);
    let float = super::drawing::float_kind(cx, block);
    let in_flow = !cx.note_style
        && cx.cell.1 == 0
        && cx.render.floats.open == 0
        && !(cx.enclosing.iter()).any(|b| b.margin || super::drawing::float_kind(cx, b).is_some());
    // Layout starts no page of another master for what is in a cell, a
    // float, a note or a column set.
    let paged = in_flow
        && float.is_none()
        && !block.margin
        && !(cx.enclosing.iter()).any(|b| column_set(props, &b.style).is_some());
    match block.style.value(props, props.builtin("break-before")) {
        Some(Value::Call(..)) if paged => {
            if let Some(master) = self::named(props, block) {
                // In the one column of another master's page, however deep.
                let depth = cx.sections.stack.len();
                let paged = cx.sections.one.iter().rev().take(depth).any(|one| *one);
                cx.sections.stack.push(master.into());
                // Further inside the body, it stays in the set around it.
                let within = in_one(cx, block)
                    || paged
                    || (cx.enclosing.iter())
                        .any(|b| cx.sections.runs.get(&b.location) == Some(&true));
                let one = page_columns(cx.sections.styled, Some(master)).is_some()
                    && (within || cx.one_column.set(block));
                cx.sections.one.push(one);
                named = true;
                use_master(cx);
            }
        }
        Some(Value::Keyword(k)) if matches!(k.as_str(), "odd-page" | "even-page") => {
            start = Some(match k.as_str() {
                "odd-page" => SectionStart::OddPage,
                _ => SectionStart::EvenPage,
            });
        }
        _ => {}
    }
    let set = !cx.note_style && cx.cell.1 == 0 && enter_set(cx, block);
    if set || named {
        // Layout takes the padding of a set, and of the blocks around it,
        // off before it makes the columns, and off a body once.
        let shared = match (set, current_columns(cx)) {
            (true, Some(columns)) => {
                let inset = |b: &TextBlock| {
                    let inset = super::body::block_box(props, b).inset();
                    inset.left + inset.right
                };
                let around = cx.enclosing.iter().map(|b| inset(b));
                let padding = around.fold(inset(block), |sum, inset| sum + inset);
                padding * (f64::from(columns.count - 1) / f64::from(columns.count))
            }
            _ => Abs::zero(),
        };
        note_body(cx, cx.width + shared);
    } else if in_flow
        && matches!(float, Some(super::drawing::FloatKind::Placed))
        && current_columns(cx).is_some()
        && matches!(
            block.style.value(props, props.builtin("float-area")),
            Some(Value::Keyword(k)) if k.as_str() == "page"
        )
    {
        // Such a float is as wide as the page's body, not as a column.
        let across = across(cx);
        note_body(cx, across);
    }
    if named || turned || start.is_some() || set {
        let master = cx.sections.stack.last().cloned();
        let columns = set_now(cx);
        cx.sections.changes.push(Change {
            from,
            master,
            start,
            set: columns,
        });
    }
    Entered {
        named,
        from,
        set,
        outer: Some(outer),
    }
}

/// Notes the section a run-in element starts (`break-before: odd-page` or
/// `even-page`) at the draft written next, the first of its line.
pub(super) fn starts_line(cx: &mut Cx<'_>, block: &TextBlock) {
    let start = match block
        .style
        .value(cx.props, cx.props.builtin("break-before"))
    {
        Some(Value::Keyword(k)) if k.as_str() == "odd-page" => SectionStart::OddPage,
        Some(Value::Keyword(k)) if k.as_str() == "even-page" => SectionStart::EvenPage,
        _ => return,
    };
    cx.sections.changes.push(Change {
        from: cx.drafts.len(),
        master: cx.sections.stack.last().cloned(),
        start: Some(start),
        set: set_now(cx),
    });
}

/// Opens the column set of a block whose `columns` asks for two or more,
/// or the one column of a block that spans the columns it stands in
/// (`column-span: all`), as a continuous section of its own (SPEC §13.2);
/// whether it opened one. Word nests no sections, so a set in a set
/// keeps the outer set's columns, and what Word cannot express is listed
/// in the export report. A set that layout sets as one column opens none
/// (D-1344-3).
fn enter_set(cx: &mut Cx<'_>, block: &TextBlock) -> bool {
    let props = cx.props;
    let around = current_columns(cx);
    let own = opens(cx, block);
    let spans = spans(cx, block);
    let element = block.element.to_string();
    let at = Some(cx.id(block.span, block.location));
    let omit_at = |cx: &mut Cx<'_>, property: &str| {
        cx.omitted.push(folio_ooxml::docx::Omitted {
            property: property.to_owned(),
            element: element.clone(),
            at,
        });
    };
    if let Some((columns, mapping)) = own {
        if around.is_some() {
            omit_at(cx, props.get(mapping.count).name.name.as_str());
            return false;
        }
        // What Word cannot express, such as columns filled in order, which
        // Word does only where the section after the set starts a page.
        for property in unexpressed(props, mapping, &block.style) {
            omit_at(cx, property);
        }
        let outer = cx.width;
        cx.sections.sets.push((Some(columns), outer));
        cx.width = column_width(outer, Some(columns));
        return true;
    }
    // A float takes no `column-span` (D-1127-1 = C): it stays in the set's
    // section, as it stays in its column on the page.
    if spans && around.is_some() && !block.float {
        // Across the set: as wide as the set's own blocks are together.
        let outer = cx.width;
        let across = across(cx);
        cx.sections.sets.push((None, outer));
        cx.width = across;
        return true;
    }
    false
}

/// How wide the blocks of the column set or columned page the blocks
/// written now are in are together.
fn across(cx: &Cx<'_>) -> Abs {
    if let Some((_, width)) = cx.sections.sets.last() {
        return *width;
    }
    let styled = cx.sections.styled;
    let name = cx.sections.stack.last().map(EcoString::as_str);
    let page = &styled.master(name, false, false).page;
    PageMaster::of(page, &styled.properties).body.size.width
}

/// Notes a block that ends: the master after it, and the drafts of a
/// block that may set a running mark.
pub(super) fn leave<'a>(cx: &mut Cx<'a>, block: &'a TextBlock, entered: Entered) {
    let to = cx.drafts.len();
    if entered.set
        && let Some((_, outer)) = cx.sections.sets.pop()
    {
        cx.width = outer;
        if fills_in_order(cx.props, &block.style) {
            cx.sections.in_order.push(to);
        }
    }
    if entered.named {
        cx.sections.stack.pop();
        cx.sections.one.pop();
        use_master(cx);
    }
    if entered.named || entered.set {
        let master = cx.sections.stack.last().cloned();
        let set = set_now(cx);
        cx.sections.changes.push(Change {
            from: to,
            master,
            start: None,
            set,
        });
    }
    if let Some(outer) = entered.outer
        && body_at(cx, to) != outer
    {
        note_body(cx, outer);
    }
    if !cx.note_style && block.part.is_none() && sets_mark(cx, block) {
        // Its first paragraph of text, as the core takes a mark's text
        // from (SPEC §7.8): not a space or a picture before it.
        let text = (entered.from..to).find(|&d| {
            cx.drafts[d].items.iter().any(|item| {
                matches!(
                    item,
                    Item::Styled { .. } | Item::Inline(Inline::Run(_) | Inline::Math(_))
                )
            })
        });
        if let Some(draft) = text {
            cx.sections.marks.push((block, draft));
        }
    }
}

/// Whether a block sets a running mark (SPEC §7.8): `running-mark: true`,
/// or `auto` on a heading or a section.
fn sets_mark(cx: &Cx<'_>, block: &TextBlock) -> bool {
    match block
        .style
        .value(cx.props, cx.props.builtin("running-mark"))
    {
        Some(Value::Bool(sets)) => *sets,
        _ => {
            block.element.namespace.is_none()
                && match block.element.name.as_str() {
                    "heading" => true,
                    "section" => folio_core::model::section_sets_mark(block),
                    _ => false,
                }
        }
    }
}

/// Whether `block` is an element `name` names in `first-mark(name)`: a
/// built-in element by its name, a component's by its name, qualified or
/// not.
fn is_of(block: &TextBlock, name: &str) -> bool {
    let element = &block.element;
    element.name.as_str() == name
        || element.namespace.as_ref().is_some_and(|ns| {
            name.strip_prefix(ns.as_str())
                .and_then(|r| r.strip_prefix('.'))
                == Some(element.name.as_str())
        })
}

/// The sections of the document, each from the index of its first draft,
/// with its master's headers and footers, made once the body's drafts
/// are; [`finish`] gives them their blocks once the body is made.
pub(super) struct Made {
    sections: Vec<Section>,
    /// For each section, the furniture drafts of its headers' and its
    /// footers' default, first and even kinds.
    furniture: Vec<[Option<usize>; 6]>,
    /// For each section, the drawings its headers' default, first and even
    /// kinds hold: its master's backdrop ([`super::backdrops`]).
    backdrops: Vec<[Vec<Anchored>; 3]>,
    /// The first furniture draft: the body's drafts are those before it.
    first_draft: usize,
    /// The running marks' fields.
    pending: Vec<Pending>,
    pub(super) mirrored: bool,
    pub(super) even_and_odd: bool,
}

/// One section before its headers and footers: the draft it starts at,
/// its master, its columns where a set or spanning block gives them, and
/// how it starts.
struct Plan {
    from: usize,
    master: Option<EcoString>,
    set: Option<Option<Columns>>,
    start: SectionStart,
    /// Whether the columns of the section before it end where it starts,
    /// and do not only go on from another page.
    ends_set: bool,
}

/// Whether a section starts on an odd or an even page.
fn by_side(start: SectionStart) -> bool {
    matches!(start, SectionStart::OddPage | SectionStart::EvenPage)
}

/// Makes the sections from what the walk recorded, with their headers and
/// footers, and lists what Word cannot express.
pub(super) fn make(
    cx: &mut Cx<'_>,
    styled: &Styled,
    template: Option<&folio_ooxml::docx::dotx::DocxTemplate>,
) -> Made {
    let props = &*styled.properties;
    let mut plans = plans(&cx.sections.changes);
    // A document that ends in columns ends with an empty continuous
    // section, so that Word balances them (SPEC §13.2), in place of the
    // sections after its last draft, which hold nothing.
    let end = cx.drafts.len();
    if plans.len() > 1 && plans.iter().any(|p| p.from >= end) && plans[0].from < end {
        plans.retain(|p| p.from < end);
    }
    if let Some(last) = plans.last().filter(|p| p.from < end) {
        let columns = last
            .set
            .unwrap_or_else(|| page_columns(styled, last.master.as_deref()));
        if columns.is_some() {
            plans.push(Plan {
                from: end,
                master: last.master.clone(),
                set: Some(None),
                start: SectionStart::Continuous,
                ends_set: true,
            });
        }
    }
    balance(cx, styled, &mut plans);
    // Each section but the first starts a page, which the baseline grid's
    // padding starts anew from, unless it only changes the columns.
    let starts = plans
        .iter()
        .skip(1)
        .filter(|p| p.start != SectionStart::Continuous)
        .map(|p| p.from)
        .collect();
    super::grid::starts(cx, starts);
    let refs = cx.refs.clone();

    let value =
        |style: &ComputedStyle, name: &str| style.value(props, props.builtin(name)).cloned();
    let default = styled.master(None, false, false);
    let mirrored =
        matches!(value(&default.page, "sides"), Some(Value::Keyword(k)) if k.as_str() == "two");
    let differs = |a: &ComputedStyle, b: &ComputedStyle| {
        value(a, "content") != value(b, "content")
            || value(a, "extend") != value(b, "extend")
            || styles::run_format(props, a, &refs) != styles::run_format(props, b, &refs)
            || styles::paragraph_format(props, a) != styles::paragraph_format(props, b)
    };
    // Whether two masters' headers or footers reach differently far past
    // their text, as one with a margin column and one without do.
    let reaches = |a: &MasterStyle, b: &MasterStyle| {
        let written = PageMaster::of(&b.page, props);
        let of = |m: &MasterStyle| {
            let master = PageMaster::of(&m.page, props);
            [&m.header, &m.footer].map(|style| Reach::of(style, &master, &written, props))
        };
        of(a) != of(b)
    };
    let even_and_odd = mirrored
        || plans.iter().any(|plan| {
            let name = plan.master.as_deref();
            let (right, left) = (
                styled.master(name, false, false),
                styled.master(name, false, true),
            );
            differs(&right.header, &left.header)
                || differs(&right.footer, &left.footer)
                || right.parts != left.parts
                || reaches(right, left)
                || right.backdrop != left.backdrop
        });

    let numberings = numbers(cx, styled, &plans, mirrored);
    let mut places = pages_before(&numberings, &plans);
    // A template's own header or footer takes away the start at 0 (below),
    // which its number would print.
    let lends = |header: bool| {
        template.is_some_and(|template| template.lends(header))
            && !plans.first().is_some_and(|plan| {
                prints_part(cx, styled, plan, header, places[0], &numberings.sections[0])
            })
    };
    if lends(true) || lends(false) {
        places.iter_mut().for_each(|place| {
            place.take_if(|before| *before != 0);
        });
    }
    // Whether the document shows the numbers of pages in its text.
    let refers = resolve_counters(cx.db, cx.build)
        .as_ref()
        .is_some_and(|counted| !counted.resolution.page_targets().is_empty());
    let first_draft = cx.drafts.len();
    let mut pending = Vec::new();
    let mut furnished = Vec::with_capacity(plans.len());
    let mut backdrops = Vec::with_capacity(plans.len());
    // The masters whose pages have been checked, so that what is left out
    // of each is reported once.
    let mut checked: Vec<Option<EcoString>> = Vec::new();
    let mut sections = Vec::with_capacity(plans.len());
    for (index, plan) in plans.iter().enumerate() {
        let name = plan.master.as_deref();
        let right = styled.master(name, false, false);
        let left = styled.master(name, false, true);
        let first = styled.master(name, true, false);
        let master = PageMaster::of(&right.page, props);
        // `page:first` is the build's first page: the first section's.
        let title_page = index == 0
            && (differs(&first.header, &right.header)
                || differs(&first.footer, &right.footer)
                || first.parts != right.parts
                || reaches(first, right)
                || numberings.first != numberings.sections[0].pattern
                || first.backdrop != right.backdrop);
        let label = |prefix: &str| match name {
            Some(name) => format!("page.{name}{prefix}"),
            None => format!("page{prefix}"),
        };
        if index == 0 && PageMaster::of(&first.page, props) != master {
            omit_page(cx, &first.page, &right.page, props, &label(":first"));
        }
        if numberings.sections[index].turned {
            if even_and_odd {
                omit(cx, "sides", &label(""));
            }
            if plans.iter().any(|p| by_side(p.start)) {
                omit(cx, "break-before", &label(""));
            }
        }
        // A left-hand page is the right-hand one mirrored where the
        // document is two-sided, and the same where it is not.
        let fresh = !checked.contains(&plan.master);
        if fresh {
            checked.push(plan.master.clone());
            if PageMaster::of(&left.page, props) != master {
                omit_page(cx, &left.page, &right.page, props, &label(":left"));
            }
            // A section's pages are numbered as one (D-881-1).
            if value(&left.page, "page-numbering") != value(&right.page, "page-numbering") {
                omit(cx, "page-numbering", &label(":left"));
            }
            if let Some(pattern) = numberings.sections[index].parsed() {
                if word_format(pattern.symbol).is_none() || numberings.sections[index].doubled {
                    omit(cx, "page-numbering", &label(""));
                }
                // Word's fields show a page's number without the text
                // around it, once it updates them.
                if refers && !(pattern.prefix.is_empty() && pattern.suffix.is_empty()) {
                    fixed_text(cx, "page-numbering", &label(""));
                }
            }
            // Word mirrors the margins of every section or of none.
            if value(&right.page, "sides") != value(&default.page, "sides") {
                omit(cx, "sides", &label(""));
            }
        }
        let mut section = Section {
            page: setup(&master, right, styled),
            start: plan.start,
            title_page,
            numbering: numberings.sections[index].word,
            grid: master.grid.map(|g| twips(g.step).clamp(20, 31_680)),
            columns: plan.set.unwrap_or_else(|| page_columns(styled, name)),
            balances: plan.start == SectionStart::Continuous
                && ends_balanced(cx, styled, &plans, index),
            ..Section::default()
        };
        // The cached result of a page number: an odd page's for odd pages
        // and the first, an even page's for even pages. Word updates it as
        // it lays pages out.
        let on = |page: u32, first: bool| Numbered {
            page,
            pattern: match first {
                true => numberings.first.clone(),
                false => numberings.sections[index].pattern.clone(),
            },
            fixed: first && numberings.first != numberings.sections[index].pattern,
            count: match first {
                true => numberings.first_count.clone(),
                false => numberings.sections[index].count.clone(),
            },
            place: places[index].map(|before| WordPage {
                before,
                at: if first { 1 } else { page + before },
                format: numberings.sections[index].word.format,
                // Word takes a page's side from its number.
                left: match (first, even_and_odd) {
                    (true, _) => Some(false),
                    (false, true) => Some((page + before).is_multiple_of(2)),
                    (false, false) => None,
                },
            }),
        };
        let numbers = [on(1, false), on(1, true), on(2, false)];
        let mut drafts = [None; 6];
        // Word has one distance for the headers of a section, so the
        // tallest line's.
        for footer in [false, true] {
            let line = [(true, right), (title_page, first), (even_and_odd, left)]
                .into_iter()
                .filter(|(on, _)| *on)
                .filter_map(|(_, m)| {
                    let style = if footer { &m.footer } else { &m.header };
                    drawn_line(cx, style, &m.parts, footer)
                })
                .max();
            section.furniture_lines[usize::from(footer)] = line;
        }
        // Whether the page is Folio's, not the size or margins a template
        // gives it.
        let own_page = template.is_none_or(|template| {
            let mut page = section.page;
            template.set_page(&mut page);
            page == section.page
        });
        let left_master = PageMaster::of(&left.page, props);
        // Word sets the first page and the left-hand ones with the margins
        // of the right-hand ones, mirrored where the document is.
        let (left_master, left_written) = match mirrored {
            true => (left_master.mirrored(), master.mirrored()),
            false => (left_master, master),
        };
        let reach = |style: &ComputedStyle, of: &PageMaster, written: &PageMaster| {
            Reach::of(style, of, written, props).filter(|_| own_page)
        };
        for (at, part) in [(0, "header"), (3, "footer")] {
            let stops = template.map_or_else(Vec::new, |template| template.tab_stops(part));
            let of = |m: &MasterStyle| match part {
                "header" => m.header.clone(),
                _ => m.footer.clone(),
            };
            drafts[at] = furniture(
                cx,
                part,
                &of(right),
                &right.parts,
                &numbers[0],
                reach(&of(right), &master, &master).map(|r| (r, &*stops)),
                &mut pending,
            );
            if title_page {
                drafts[at + 1] = furniture(
                    cx,
                    part,
                    &of(first),
                    &first.parts,
                    &numbers[1],
                    reach(&of(first), &PageMaster::of(&first.page, props), &master)
                        .map(|r| (r, &*stops)),
                    &mut pending,
                );
            }
            if even_and_odd {
                drafts[at + 2] = furniture(
                    cx,
                    part,
                    &of(left),
                    &left.parts,
                    &numbers[2],
                    reach(&of(left), &left_master, &left_written).map(|r| (r, &*stops)),
                    &mut pending,
                );
            }
            // Its reach is Folio's page's, which the template's may not hold.
            let reaching = [right, first, left].iter().any(|m| {
                let master = PageMaster::of(&m.page, props);
                Reach::of(&of(m), &master, &master, props).is_some()
            });
            if !own_page && reaching && drafts[at..at + 3].iter().any(Option::is_some) {
                omit(cx, "extend", &format!("page {part}"));
            }
        }
        // A template's own footer prints Word's number on every page.
        let lent = template.is_some_and(|template| {
            [0, 3]
                .into_iter()
                .any(|at| drafts[at..at + 3].iter().all(Option::is_none) && template.lends(at == 0))
        });
        if lent {
            if index == 0 && numberings.first != numberings.sections[0].pattern {
                omit(cx, "page-numbering", &label(":first"));
                // The template's would print 0.
                section.numbering.start = None;
            }
            if fresh && numberings.sections[index].pattern.is_none() {
                omit(cx, "page-numbering", &label(""));
            }
        }
        furnished.push(drafts);
        // A backdrop is placed on Folio's page and written in a header of the
        // document's own: a template that gives the page another size or
        // margins, or the section its headers, leaves it out.
        let kept = own_page
            && template.is_none_or(|template| {
                drafts[..3].iter().any(Option::is_some) || !template.lends_headers()
            });
        let mut backdrop = |on: bool, style: &MasterStyle, mirrored| {
            if !on || style.backdrop.is_none() {
                return Vec::new();
            }
            if !kept {
                super::page_backdrops::omit(cx, style);
                return Vec::new();
            }
            super::page_backdrops::anchors(cx, style, mirrored)
        };
        backdrops.push([
            backdrop(true, right, false),
            backdrop(title_page, first, false),
            backdrop(even_and_odd, left, mirrored),
        ]);
        section.from = plan.from;
        sections.push(section);
    }

    // The pages of the `blank` master are Word's own blank pages.
    let blank = styled.master(Some("blank"), false, false);
    let multiple =
        matches!(value(&default.page, "page-count-multiple"), Some(Value::Int(n)) if n > 1);
    let breaks = plans.iter().any(|p| by_side(p.start));
    if multiple {
        omit(cx, "page-count-multiple", "page");
    }
    if (multiple || breaks)
        && !matches!(
            value(&blank.page, "content"),
            None | Some(Value::None | Value::Auto)
        )
    {
        omit(cx, "content", "page.blank");
    }
    // A blank page Word adds is one of the section before it.
    if (multiple || breaks) && blank.backdrop != default.backdrop {
        super::page_backdrops::omit(cx, blank);
    }
    if multiple || breaks {
        let (default, left) = (
            styled.master(None, false, false),
            styled.master(None, false, true),
        );
        for (part, mine, others) in [
            (
                "page.blank header",
                &blank.header,
                [&default.header, &left.header],
            ),
            (
                "page.blank footer",
                &blank.footer,
                [&default.footer, &left.footer],
            ),
        ] {
            if others.iter().any(|other| differs(mine, other)) {
                omit(cx, "content", part);
            }
        }
    }
    Made {
        sections,
        furniture: furnished,
        backdrops,
        first_draft,
        pending,
        mirrored,
        even_and_odd,
    }
}

/// Whether a set of columns that Word is to balance ends where the section
/// at `at` starts. A set filled in order is not, but for its columns above
/// a block that spans them (SPEC §13.2).
fn ends_balanced(cx: &Cx<'_>, styled: &Styled, plans: &[Plan], at: usize) -> bool {
    let Some(before) = at.checked_sub(1).map(|b| &plans[b]) else {
        return false;
    };
    let next = &plans[at];
    let page = &styled.master(before.master.as_deref(), false, false).page;
    let (columns, ordered) = match before.set {
        Some(set) => (set, cx.sections.in_order.contains(&next.from)),
        None => (
            columns_of(cx.props, page),
            fills_in_order(cx.props, page) && next.master != before.master,
        ),
    };
    next.ends_set && columns.is_some() && !ordered
}

/// Puts an empty continuous section of one column between a set of columns
/// that ends and a section after it that starts a page, as Word balances
/// columns only before a continuous section (SPEC §13.2, D-1956-1). A set
/// filled in order needs none: so Word fills it before a new page.
fn balance(cx: &Cx<'_>, styled: &Styled, plans: &mut Vec<Plan>) {
    for at in (1..plans.len()).rev() {
        if plans[at].start != SectionStart::Continuous && ends_balanced(cx, styled, plans, at) {
            let empty = Plan {
                from: plans[at].from,
                master: plans[at - 1].master.clone(),
                set: Some(None),
                start: SectionStart::Continuous,
                ends_set: true,
            };
            plans.insert(at, empty);
        }
    }
}

/// The sections of the drafts: one from the first draft, and another
/// wherever the master or the columns change or a page is asked for.
/// Consecutive blocks of one master and columns share a section. A
/// section starts on the next page where its master changes, and below
/// the one before where only its columns do (SPEC §13.2).
fn plans(changes: &[Change]) -> Vec<Plan> {
    // Each plan with the start asked of it, if any.
    let mut plans: Vec<(Plan, Option<SectionStart>)> = vec![(
        Plan {
            from: 0,
            master: None,
            set: None,
            start: SectionStart::NextPage,
            ends_set: false,
        },
        None,
    )];
    // The draft where a set last ended.
    let mut ended = None;
    for change in changes {
        let (last, asked) = plans.last_mut().expect("there is a first section");
        if last.from == change.from {
            // No draft is on the section before: it is this one.
            last.master = change.master.clone();
            last.set = change.set;
            if change.start.is_some() {
                *asked = change.start;
            }
        } else if change.master != last.master || change.set != last.set || change.start.is_some() {
            plans.push((
                Plan {
                    from: change.from,
                    master: change.master.clone(),
                    set: change.set,
                    start: SectionStart::NextPage,
                    ends_set: false,
                },
                change.start,
            ));
        }
        let n = plans.len();
        if n > 1 {
            let before = &plans[n - 2].0;
            let ends = change.master != before.master || change.set != before.set;
            let last = &mut plans[n - 1].0;
            if ends {
                ended = Some(last.from);
            }
            // Also where a set of the same columns started there since.
            last.ends_set = ended == Some(last.from);
        }
        // A section that only continues the one before it is not one.
        if n > 1
            && plans[n - 1].1.is_none()
            && plans[n - 2].0.master == plans[n - 1].0.master
            && plans[n - 2].0.set == plans[n - 1].0.set
        {
            plans.pop();
        }
    }
    let mut out: Vec<Plan> = Vec::with_capacity(plans.len());
    for (mut plan, asked) in plans {
        plan.start = match (asked, out.last()) {
            (Some(start), _) => start,
            (None, Some(before)) if before.master == plan.master => SectionStart::Continuous,
            _ => SectionStart::NextPage,
        };
        out.push(plan);
    }
    out
}

/// Gives the made sections their first blocks in the body, from the
/// drafts they start at, and their headers and footers: the furniture's
/// paragraphs, which the style mapping styled with the body's and which
/// are taken off the body's end, with the running marks' fields made from
/// the body's styles.
pub(super) fn finish(
    cx: &mut Cx<'_>,
    made: Made,
    body: &mut Vec<Block>,
    styles: &[ParagraphStyle],
) -> Vec<Section> {
    let blocks = cx.sections.block_of.clone();
    let start = blocks.get(made.first_draft).copied().unwrap_or(body.len());
    let mut furniture: Vec<Paragraph> = body
        .split_off(start.min(body.len()))
        .iter()
        .map(|b| paragraph_of(b).clone())
        .collect();
    let at = |draft: usize| blocks.get(draft).map(|&b| b - start);
    // Each paragraph's placeholders, by place: the marks' fields, counted
    // as the draft counts them, as runs it held apart may be joined.
    let placeholders: Vec<Vec<usize>> = furniture
        .iter()
        .map(|p| {
            (0..p.content.len())
                .filter(|&i| matches!(&p.content[i], Inline::Field(f) if f.instruction.is_empty()))
                .collect()
        })
        .collect();
    for mark in &made.pending {
        let field = style_ref(cx, body, styles, &mark.name, mark.last);
        let Some(index) = at(mark.draft) else {
            continue;
        };
        let Some(&at) = placeholders.get(index).and_then(|p| p.get(mark.inline)) else {
            continue;
        };
        let Some(paragraph) = furniture.get_mut(index) else {
            continue;
        };
        match field {
            Some(mut field) => {
                // In the look of the item it stands in.
                if let Inline::Field(placeholder) = &paragraph.content[at] {
                    field.format = placeholder.format.clone();
                }
                paragraph.content[at] = Inline::Field(field);
            }
            None => omit(cx, mark.function, &mark.element),
        }
    }
    // A mark that could not be made is left out.
    for paragraph in &mut furniture {
        paragraph
            .content
            .retain(|i| !matches!(i, Inline::Field(f) if f.instruction.is_empty()));
        tidy(&mut paragraph.content);
    }
    let paragraphs = |draft: Option<usize>| -> Vec<Paragraph> {
        draft
            .and_then(at)
            .and_then(|i| furniture.get(i))
            .filter(|p| !p.content.is_empty())
            .cloned()
            .into_iter()
            .collect()
    };
    let end = body.len();
    let sections: Vec<Section> = made
        .sections
        .into_iter()
        .zip(made.furniture)
        .zip(made.backdrops)
        .map(|((mut section, drafts), backdrops)| {
            section.from = match blocks.get(section.from) {
                Some(&block) if section.from < made.first_draft => block,
                // After the body's last draft: at its end.
                _ => end,
            };
            for (set, at) in [(&mut section.headers, 0), (&mut section.footers, 3)] {
                set.default = paragraphs(drafts[at]);
                set.first = paragraphs(drafts[at + 1]);
                set.even = paragraphs(drafts[at + 2]);
            }
            let [default, first, even] = backdrops;
            super::page_backdrops::into_header(&mut section.headers.default, default);
            super::page_backdrops::into_header(&mut section.headers.first, first);
            super::page_backdrops::into_header(&mut section.headers.even, even);
            section
        })
        .collect();
    let ends: Vec<usize> = (sections.iter().skip(1))
        .filter(|s| s.start != SectionStart::Continuous)
        .map(|s| s.from)
        .chain([end])
        .collect();
    super::tables::settle_partings(body, &ends, styles);
    let mut sections = sections;
    // An easy-to-edit document's empty section, which balances the columns
    // above it, holds an ordinary empty line.
    if cx.plain.is_some() {
        for at in (1..sections.len()).rev() {
            let from = sections[at].from;
            let next = sections.get(at + 1).map_or(body.len(), |next| next.from);
            let after_columns = sections[at - 1].columns.is_some();
            if from == next && after_columns && sections[at].start == SectionStart::Continuous {
                body.insert(from, Block::Paragraph(super::plain::spacer()));
                sections[at].balances = false;
                for later in &mut sections[at + 1..] {
                    later.from += 1;
                }
            }
        }
    }
    sections
}

/// Lists in the export report the properties of `page` that differ from
/// `base`'s and that a section cannot give some of its pages alone.
fn omit_page(
    cx: &mut Cx<'_>,
    page: &ComputedStyle,
    base: &ComputedStyle,
    props: &Properties,
    element: &str,
) {
    for property in [
        "page-size",
        "margin-top",
        "margin-bottom",
        "margin-inner",
        "margin-outer",
    ] {
        let id = props.builtin(property);
        if page.value(props, id) != base.value(props, id) {
            omit(cx, property, element);
        }
    }
}

/// How far a header or footer widened over the margin column reaches past
/// the text of Word's page (D-2051-2).
#[derive(Debug, Clone, Copy, PartialEq)]
struct Reach {
    /// On the left; negative where it starts inside the text.
    before: Abs,
    /// On the right.
    after: Abs,
    /// The width of the text.
    text: Abs,
}

impl Reach {
    /// That of a header or footer of `master` on a page Word sets with the
    /// margins of `written`, on the paper; `None` for one as wide as its
    /// own page's text.
    fn of(
        style: &ComputedStyle,
        master: &PageMaster,
        written: &PageMaster,
        props: &Properties,
    ) -> Option<Self> {
        let wide = master.furniture_region(Region::Header, Extend::of(style, props));
        if wide.size.width <= master.region(Region::Body).size.width {
            return None;
        }
        let text = written.region(Region::Body);
        let end = (wide.origin.x + wide.size.width).min(written.size.width);
        Some(Self {
            before: text.origin.x - wide.origin.x.max(Abs::zero()),
            after: end - text.origin.x - text.size.width,
            text: text.size.width,
        })
    }
}

/// The height of the line of a header or footer whose drawings make it
/// taller than its text, in twentieths of a point (D-2058-2); `None` for
/// one whose drawings do not.
fn drawn_line(
    cx: &Cx<'_>,
    style: &ComputedStyle,
    parts: &FurnitureParts,
    footer: bool,
) -> Option<u32> {
    // Its items take the place of its own `content` where any has one.
    let items = if footer { &parts.footer } else { &parts.header };
    let has_items = items.iter().any(|item| {
        !matches!(
            item.value(cx.props, cx.props.builtin("content")),
            None | Some(Value::None | Value::Auto)
        )
    });
    let tallest = (parts.drawings.iter())
        .filter(|held| held.footer == footer && held.item.is_some() == has_items)
        .flat_map(|held| &held.drawings)
        .filter_map(|drawing| folio_core::layout::drawn_furniture(cx.db, cx.build, drawing))
        .map(|drawn| drawn.fragment().size.height)
        .reduce(Abs::max)?;
    // It stands on the baseline, above what the text sets below it: about a
    // quarter of its font's size.
    // The text's own line is about 1.2 times that size.
    let size = match style.value(cx.props, cx.props.builtin("font-size")) {
        Some(Value::Length(size)) => *size,
        _ => Abs::zero(),
    };
    let line = tallest + size * 0.25;
    (line > size * 1.2).then(|| twips(line))
}

/// Lists a property left out of the document in the export report.
fn omit(cx: &mut Cx<'_>, property: &str, element: &str) {
    cx.omitted.push(folio_ooxml::docx::Omitted {
        property: property.to_owned(),
        element: element.to_owned(),
        at: None,
    });
}

/// A running mark's field, made once the body's styles are.
struct Pending {
    /// The draft of the furniture paragraph, and which of its
    /// placeholder fields (fields without an instruction) is the mark's,
    /// counted from 0.
    draft: usize,
    inline: usize,
    /// The element whose marks it prints, and whether the last.
    name: EcoString,
    last: bool,
    /// `first-mark` or `last-mark`, and the part it is in, for the report.
    function: &'static str,
    element: String,
}

/// How the pages of the document are numbered (D-881-1).
struct Numberings {
    /// The `page-numbering` of the document's first page.
    first: Option<EcoString>,
    /// The count of the pages with it.
    first_count: Count,
    /// Each section's.
    sections: Vec<SectionNumbers>,
}

/// How the pages of a section are numbered.
struct SectionNumbers {
    /// Its master's `page-numbering`, `None` for pages without a number.
    pattern: Option<EcoString>,
    /// The section's own format and first number.
    word: PageNumbering,
    /// Whether it starts at an odd number on an even page, or the other
    /// way round: Word takes the sides of pages from their numbers.
    turned: bool,
    /// Whether its letters go on past *aa*, where Word has *bb* and Folio
    /// *ab*.
    doubled: bool,
    /// What `page-count()` is on its pages.
    count: Count,
}

impl SectionNumbers {
    fn parsed(&self) -> Option<PagePattern<'_>> {
        self.pattern.as_deref().and_then(PagePattern::parse)
    }
}

/// What gives the count of the pages of a numbering in Word.
#[derive(Debug, Clone, PartialEq)]
enum Count {
    /// `NUMPAGES`: every page of the document has the numbering.
    Document,
    /// `SECTIONPAGES`, with its result: the pages of one section have it.
    Section(u64),
    /// Text: Word counts no such run of pages.
    Fixed(u64),
}

/// The page numbers a header or footer prints.
#[derive(Debug, Clone, PartialEq)]
pub(super) struct Numbered {
    /// The page its fields' results are of.
    page: u32,
    /// Its `page-numbering`, `None` for a page without a number.
    pattern: Option<EcoString>,
    /// Whether its number is text: a first page numbered in another way
    /// than its section.
    fixed: bool,
    count: Count,
    /// What Word's fields say of the page's place in the document; `None`
    /// where they do not give it.
    place: Option<WordPage>,
}

/// How Word's `PAGE` gives a page's place in the document.
#[derive(Debug, Clone, Copy, PartialEq)]
struct WordPage {
    /// How many pages of the document `PAGE` does not count.
    before: u32,
    /// The place, from 1, of the page its fields' results are of: one of
    /// the document's first two, as sections share a header or footer of
    /// the same content and Word computes it for each page.
    at: u32,
    /// How `PAGE` writes numbers.
    format: PageNumberFormat,
    /// The side of the pages the header or footer is on, `None` for both.
    left: Option<bool>,
}

/// How many pages before each section's `PAGE` does not count, `None` where
/// that depends on where Word breaks the pages: from a section that starts
/// its numbers anew, or on an odd or even page, for which Word may add a
/// blank page that `NUMPAGES` does not count.
fn pages_before(numberings: &Numberings, plans: &[Plan]) -> Vec<Option<u32>> {
    if plans.iter().skip(1).any(|plan| by_side(plan.start)) {
        return vec![None; plans.len()];
    }
    let mut before = Some(0);
    (numberings.sections.iter().enumerate())
        .map(|(at, section)| {
            if let Some(start) = section.word.start {
                before = (at == 0 && start <= 1).then(|| 1 - start);
            }
            before
        })
        .collect()
}

/// Word's page number format for a counting symbol; `None` for `*`.
fn word_format(symbol: char) -> Option<PageNumberFormat> {
    Some(match symbol {
        '1' => PageNumberFormat::Decimal,
        'i' => PageNumberFormat::LowerRoman,
        'I' => PageNumberFormat::UpperRoman,
        'a' => PageNumberFormat::LowerLetter,
        'A' => PageNumberFormat::UpperLetter,
        _ => return None,
    })
}

/// The `page-numbering` of a master, `None` for pages without a number.
fn page_numbering(props: &Properties, style: &MasterStyle) -> Option<EcoString> {
    match style.page.value(props, props.builtin("page-numbering")) {
        Some(Value::Str(pattern)) => Some(pattern.as_str().into()),
        Some(Value::None) => None,
        _ => Some("1".into()),
    }
}

/// Whether the document's first page is numbered in another way than its
/// section, so that Word's own number of it is not the page's. The section
/// is known once a block is entered.
pub(super) fn first_page_apart(cx: &Cx<'_>) -> bool {
    let first = cx
        .sections
        .changes
        .iter()
        .take_while(|c| c.from == 0)
        .last();
    let name = first.and_then(|change| change.master.as_deref());
    let styled = cx.sections.styled;
    page_numbering(cx.props, styled.master(name, true, false))
        != page_numbering(cx.props, styled.master(name, false, false))
}

/// The page of Folio's layout each section starts on, by index: the first
/// that has a block of it. A block that writes nothing, such as hidden
/// content, may stand before the first of a section.
fn opening_pages(cx: &Cx<'_>, plans: &[Plan]) -> Vec<Option<usize>> {
    let blocks = &cx.sections.blocks;
    let Some(pages) = settled_pages(cx) else {
        return Vec::new();
    };
    let targets: Vec<Location> = blocks.iter().map(|(_, location)| *location).collect();
    let found = pages.pages_of(&targets);
    (plans.iter().enumerate())
        .map(|(at, plan)| {
            let end = plans.get(at + 1).map_or(usize::MAX, |next| next.from);
            let first = blocks.iter().rposition(|(from, _)| *from == plan.from);
            let inside = |at: &usize| (plan.from..end).contains(&blocks[*at].0);
            (first.unwrap_or(0)..blocks.len())
                .filter(inside)
                .filter_map(|at| found[at])
                .min()
        })
        .collect()
}

/// How the pages of each section are numbered (D-881-1). Word counts on
/// from section to section, so a section says where it starts where its
/// numbering is another than the one before it: at the number Folio's
/// layout gives the page, which is 1 unless the numbering goes on after
/// pages of another. A first page of its own numbering counts as page 0 of
/// its section, so that the page after it is 1, unless it is alone there in
/// a two-sided (`mirrored`) document.
fn numbers(cx: &Cx<'_>, styled: &Styled, plans: &[Plan], mirrored: bool) -> Numberings {
    let props = &*styled.properties;
    let of = |style: &MasterStyle| page_numbering(props, style);
    let patterns: Vec<Option<EcoString>> = plans
        .iter()
        .map(|plan| of(styled.master(plan.master.as_deref(), false, false)))
        .collect();
    let first = plans.first().map_or_else(
        || Some("1".into()),
        |plan| of(styled.master(plan.master.as_deref(), true, false)),
    );
    let one = patterns.iter().all(|p| *p == first);
    let format = |pattern: &Option<EcoString>| {
        (pattern.as_deref().and_then(PagePattern::parse)).and_then(|p| word_format(p.symbol))
    };
    let lettered = |pattern: &Option<EcoString>| {
        matches!(
            format(pattern),
            Some(PageNumberFormat::LowerLetter | PageNumberFormat::UpperLetter)
        )
    };
    // The numbers of Folio's pages with their places from 0, but for the
    // blank pages that pad the document, which Word puts in itself and
    // counts in no section: needed only where they differ from their
    // places, and for letters past z.
    let pages: Vec<(usize, &Page)> = match one && !lettered(&first) {
        true => Vec::new(),
        false => settled_pages(cx).map_or_else(Vec::new, |pages| {
            (pages.pages.iter().enumerate())
                .filter(|(_, page)| {
                    page.master_name.as_deref() != Some("blank") || !page.lines.is_empty()
                })
                .collect()
        }),
    };
    let last = |pattern: &Option<EcoString>| {
        (pages.iter().map(|(_, page)| &page.number))
            .filter(|n| n.numbering == *pattern)
            .map(|n| n.count as u64)
            .max()
            .unwrap_or(1)
    };
    let count = |pattern: &Option<EcoString>| {
        let sections = patterns.iter().filter(|p| *p == pattern).count();
        let split = patterns.first().is_some_and(|p| *p != first)
            && (first == *pattern || patterns[0] == *pattern);
        match (one, sections) {
            (true, _) => Count::Document,
            (false, 1) if !split => Count::Section(last(pattern)),
            _ => Count::Fixed(last(pattern)),
        }
    };
    let opens = match pages.is_empty() {
        true => Vec::new(),
        false => opening_pages(cx, plans),
    };
    // Word takes page 0 for a left-hand page. A first page of its own
    // numbering that is alone in its section needs no such number, as the
    // next section on a new page says where it starts, so in a two-sided
    // document it stays the right-hand page 1, with its margins.
    let next = (plans.iter().enumerate().skip(1))
        .find(|(_, plan)| plan.start != SectionStart::Continuous)
        .map(|(at, _)| at);
    let end = match next {
        Some(at) => opens.get(at).copied().flatten(),
        None => Some(usize::MAX),
    };
    let alone = mirrored
        && patterns.first().is_some_and(|p| *p != first)
        && end.is_some_and(|end| pages.iter().filter(|(at, _)| *at < end).count() == 1);
    let after_cover = next.filter(|_| alone);
    let sections = (patterns.iter().enumerate())
        .map(|(at, pattern)| {
            let changes = at > 0 && (patterns[at - 1] != *pattern || after_cover == Some(at));
            // Its first number, and the place of the page.
            let start = match at {
                0 => {
                    let apart = *pattern != first && pattern.is_some();
                    (apart && !alone).then_some((0, 1))
                }
                _ if !changes => None,
                _ => {
                    // Its first page but for left-hand ones of a numbering
                    // of their own.
                    let opens = opens.get(at).copied().flatten().unwrap_or(usize::MAX);
                    let page = (pages.iter())
                        .find(|(at, page)| *at >= opens && page.number.numbering == *pattern);
                    let start = page.map_or((1, 1), |(at, page)| {
                        (u32::try_from(page.number.count).unwrap_or(1), at + 1)
                    });
                    pattern.is_some().then_some(start)
                }
            };
            SectionNumbers {
                pattern: pattern.clone(),
                word: PageNumbering {
                    format: format(pattern).unwrap_or_default(),
                    start: start.map(|(number, _)| number),
                },
                turned: start.is_some_and(|(number, place)| number as usize % 2 != place % 2),
                doubled: lettered(pattern) && last(pattern) > 27,
                count: count(pattern),
            }
        })
        .collect();
    Numberings {
        first_count: count(&first),
        first,
        sections,
    }
}

/// Lists in the export report what a header, a footer or a field holds as
/// text, which does not follow edits in Word.
fn fixed_text(cx: &mut Cx<'_>, property: &str, element: &str) {
    let root = &cx.collected.root;
    let at = cx.id(root.span, root.location);
    cx.direct.push(folio_ooxml::docx::Direct {
        property: property.to_owned(),
        element: element.to_owned(),
        reason: DirectReason::FixedText,
        at,
    });
}

/// How many pages Folio's layout of the build has, as `page-count()`'s
/// field shows it until Word counts them (D-1330-1): its settled layout
/// pass's, which reports nothing, as the build's measurements are taken.
fn page_count(cx: &Cx<'_>) -> Option<usize> {
    settled_pages(cx).map(|pages| pages.pages.len())
}

/// How many of them come up to the last with content, without the blank
/// ones that pad the document.
fn content_pages(cx: &Cx<'_>) -> Option<usize> {
    let pages = &settled_pages(cx)?.pages;
    let padding = (pages.iter().rev())
        .take_while(|page| page.master_name.as_deref() == Some("blank") && page.lines.is_empty())
        .count();
    Some(pages.len() - padding)
}

/// The pages of the build's settled layout pass.
fn settled_pages<'a>(cx: &Cx<'a>) -> Option<&'a Pages> {
    let settled = folio_core::pipeline::settle(cx.db, cx.build).clone();
    let pass = cx.build.pass_of(cx.db, settled);
    folio_core::layout::pages(cx.db, pass).as_ref()
}

/// The draft of a header or footer of style `style`: its `content` as
/// text and fields, or its items at the start, the centre and the end of
/// its line after Word's alignment tabs (`w:ptab`, D-1331-1), as a
/// paragraph that the style mapping gives the style `Header` or `Footer`
/// (`Header 2` … based on it for another look). `None` where it prints
/// nothing. Furniture of the same content and look is one draft.
fn furniture(
    cx: &mut Cx<'_>,
    part: &'static str,
    style: &ComputedStyle,
    parts: &FurnitureParts,
    page: &Numbered,
    reach: Option<(Reach, &[i32])>,
    pending: &mut Vec<Pending>,
) -> Option<usize> {
    let props = cx.props;
    let content_of = |s: &ComputedStyle| match s.value(props, props.builtin("content")) {
        None | Some(Value::None | Value::Auto) => None,
        Some(value) => Some(value.clone()),
    };
    let footer = part == "footer";
    let items = if footer { &parts.footer } else { &parts.header };
    // The items take the part's place where any has `content`.
    let item_values: Vec<Option<Value>> = items.iter().map(content_of).collect();
    let has_items = item_values.iter().any(Option::is_some);
    let value = content_of(style);
    if !has_items && value.is_none() {
        return None;
    }
    let run = styles::run_format(props, style, &cx.refs);
    let mut paragraph = styles::paragraph_format(props, style);
    let line = styles::line_height(props, style, cx.faces);
    paragraph.line = Some(line.lines());
    // Out over the margin column by indents past the text, with tab stops
    // at the middle and the end of the wider line where they are used:
    // Word's alignment tabs end at the margin (D-2051-2).
    let centred = item_values.get(1).is_some_and(Option::is_some);
    let mut own = ParagraphFormat::default();
    let (mut center, mut end) = (PositionTab::Center, PositionTab::End);
    if let Some((
        Reach {
            before,
            after,
            text,
        },
        stops,
    )) = reach
    {
        let signed = |at: Abs| (at.to_pt() * 20.0).round() as i32;
        let out = |by: Abs| Some(-signed(by)).filter(|by| *by != 0);
        own.indent_start = out(before);
        own.indent_end = out(after);
        if has_items {
            let center = centred.then(|| signed((text + after - before) / 2.0));
            let end = signed(text + after);
            own.end_tab = Some(twips(text + after));
            // Not at the stops of a template's own header style.
            let mut cleared = stops.to_vec();
            cleared.retain(|at| *at != end && Some(*at) != center);
            own.header_stops = Some(Box::new(HeaderStops { center, cleared }));
        }
        (center, end) = (PositionTab::Stop, PositionTab::Stop);
    }
    let shown = match has_items {
        true => Value::Array(
            item_values
                .iter()
                .map(|v| v.clone().unwrap_or(Value::None))
                .collect(),
        ),
        false => value.clone().unwrap_or(Value::None),
    };
    // The items' and pieces' styles too, which another master may give
    // the same content.
    let key = (
        part,
        shown,
        run.clone(),
        paragraph.clone(),
        own.clone(),
        page.clone(),
        parts.clone(),
    );
    if let Some((_, draft)) = cx.furniture_looks.iter().find(|(k, _)| *k == key) {
        return *draft;
    }
    let root = &cx.collected.root;
    let provenance = cx.id(root.span, root.location);
    let element = format!("page {part}");
    let mut content: Vec<Item> = Vec::new();
    let mut marks = Vec::new();
    if has_items {
        for (i, (item_style, value)) in items.iter().zip(&item_values).enumerate() {
            match i {
                1 if centred || reach.is_none() => {
                    content.push(Item::Inline(Inline::PositionTab(center)));
                }
                2 => content.push(Item::Inline(Inline::PositionTab(end))),
                _ => {}
            }
            let Some(value) = value else { continue };
            let name = ["start", "center", "end"][i.min(2)];
            let item = Place {
                style: item_style,
                element: format!("page {part} {name}"),
                // What the item says beyond its header's or footer's look,
                // as direct formatting the export report lists.
                styled: Some(&run),
                item: Some(i),
            };
            write_furniture(
                cx,
                &item,
                value,
                parts,
                footer,
                page,
                provenance,
                &mut content,
                &mut marks,
            );
        }
    } else if let Some(value) = &value {
        let place = Place {
            style,
            element: element.clone(),
            styled: None,
            item: None,
        };
        write_furniture(
            cx,
            &place,
            value,
            parts,
            footer,
            page,
            provenance,
            &mut content,
            &mut marks,
        );
    }
    let draft = (!tidy_items(&mut content)).then(|| {
        // The marks' places, after tidying, which keeps every field, in
        // order.
        let draft = cx.drafts.len();
        // Each mark is a placeholder, in order; no other is.
        for (inline, (_, name, function)) in marks.into_iter().enumerate() {
            pending.push(Pending {
                draft,
                inline,
                name,
                last: function == "last-mark",
                function,
                element: element.clone(),
            });
        }
        // An exact line would cut off a drawing or an item of larger text,
        // or raised or lowered text.
        let size = |run: &RunFormat| styles::complete_run(run, &cx.defaults).size;
        let larger = |item: &Item| {
            let format = match item {
                Item::Styled { run, .. } | Item::Inline(Inline::Run(run)) => &run.format,
                Item::Inline(Inline::Field(field)) => &field.format,
                _ => return false,
            };
            format.size > size(&run) || format.vert.is_some()
        };
        if super::body::grows_lines(&content) || content.iter().any(larger) {
            paragraph.line = Some(line.at_least());
        }
        let signature = Signature::new(&run, &paragraph, &cx.defaults);
        let base = match part {
            "header" => "Header",
            _ => "Footer",
        };
        let id = cx
            .styles
            .paragraph(StyleSource::Named(base.into()), signature, 0, None);
        cx.drafts.push(Draft {
            style: id,
            format: own,
            items: content,
        });
        draft
    });
    cx.furniture_looks.push((key, draft));
    draft
}

/// Where furniture is written: a header or footer, or one of its items,
/// with its style and the name the export report gives it.
struct Place<'s> {
    style: &'s ComputedStyle,
    element: String,
    /// For an item, the look of its header or footer, beyond which its
    /// own is direct formatting.
    styled: Option<&'s RunFormat>,
    /// The item's index: 0 `start`, 1 `center`, 2 `end`.
    item: Option<usize>,
}

/// Writes a `content` value of furniture at `place` into `content`: text,
/// fields for the page's number and count, the running marks (noted in
/// `marks` to be made once the styles are) and the document's fields
/// (`TITLE` and `SUBJECT`, other fields as text), and pieces in character
/// styles by their export names with a border around the run (D-1331-1).
#[allow(clippy::too_many_arguments)]
fn write_furniture(
    cx: &mut Cx<'_>,
    place: &Place<'_>,
    value: &Value,
    parts: &FurnitureParts,
    footer: bool,
    page: &Numbered,
    provenance: ProvenanceId,
    content: &mut Vec<Item>,
    marks: &mut Vec<(usize, EcoString, &'static str)>,
) {
    let props = cx.props;
    let style = place.style;
    let element = &place.element;
    let pieces = match value {
        Value::Array(items) => items.as_slice(),
        single => std::slice::from_ref(single),
    };
    let own = styles::run_format(props, style, &cx.refs);
    // A field's look: an item's own beyond its part's.
    let field_format = match place.styled {
        Some(part) => styles::run_diff(
            &styles::complete_run(&own, &cx.defaults),
            &styles::complete_run(part, &cx.defaults),
        ),
        None => RunFormat::default(),
    };
    // Word sets capitals itself (`w:caps`), but has no small letters of
    // its own: they are written so (D-1339-1).
    let lowered = matches!(
        style.value(props, props.builtin("text-transform")),
        Some(Value::Keyword(k)) if k.as_str() == "lowercase"
    );
    let lang = match style.value(props, props.builtin("lang")) {
        Some(Value::Str(lang)) => folio_text::Lang::new(lang),
        _ => None,
    };
    let text_run = |cx: &mut Cx<'_>, text: &str, content: &mut Vec<Item>| {
        let text = match lowered {
            true => {
                cx.direct.push(folio_ooxml::docx::Direct {
                    property: "text-transform".to_owned(),
                    element: element.clone(),
                    reason: DirectReason::FixedText,
                    at: provenance,
                });
                folio_text::case::transform(text, folio_text::Case::Lower, lang.as_ref())
            }
            false => text.to_owned(),
        };
        content.push(match place.styled {
            None => Item::Inline(Inline::Run(Run::new(&text, provenance))),
            Some(_) => Item::Styled {
                run: Run {
                    text,
                    // Complete, as `Made::run` diffs it with the style.
                    format: styles::complete_run(&own, &cx.defaults),
                    provenance,
                },
                math: None,
                character: None,
                mask: 0,
                otherwise: DirectReason::NoStyleEquivalent,
                element: element.clone(),
            },
        });
    };
    let field = |instruction: &str, result: String| {
        Item::Inline(Inline::Field(Field {
            instruction: instruction.into(),
            result,
            format: field_format.clone(),
            provenance,
        }))
    };
    for piece in pieces {
        match piece {
            Value::Str(text) => text_run(cx, text, content),
            Value::Call(name, args) => match name.as_str() {
                // Word numbers and counts the pages itself; the count's
                // result is Folio's layout's (D-1330-1). The text around
                // a number is typed, and what no field of Word's gives is
                // text (D-881-1).
                function @ ("page-number" | "page-count") => {
                    let Some(pattern) = page.pattern.as_deref().and_then(PagePattern::parse) else {
                        continue;
                    };
                    let count = function == "page-count";
                    let format = word_format(pattern.symbol);
                    // Small letters, by the field's own switch.
                    let small = match format.filter(|_| lowered) {
                        Some(PageNumberFormat::UpperRoman) => Some(PageNumberFormat::LowerRoman),
                        Some(PageNumberFormat::UpperLetter) => Some(PageNumberFormat::LowerLetter),
                        _ => None,
                    };
                    let (instruction, number) = match (count, &page.count) {
                        (false, _) if page.fixed => (None, u64::from(page.page)),
                        (false, _) => (Some("PAGE"), u64::from(page.page)),
                        (true, Count::Document) => (Some("NUMPAGES"), 0),
                        (true, Count::Section(n)) => (Some("SECTIONPAGES"), *n),
                        (true, Count::Fixed(n)) => (None, *n),
                    };
                    let number = match (count, &page.count) {
                        (true, Count::Document) => page_count(cx).map(|n| n as u64),
                        _ => Some(number),
                    };
                    // Word's own numbers where it has not the symbol.
                    let shown = match (number, format) {
                        (None, _) => folio_core::resolve::UNRESOLVED.into(),
                        (Some(n), None) if instruction.is_some() => eco_format!("{n}"),
                        (Some(n), _) => pattern.number(n),
                    };
                    let around = |text: &str| Some(text.to_owned()).filter(|t| !t.is_empty());
                    if let Some(prefix) = around(pattern.prefix) {
                        text_run(cx, &prefix, content);
                    }
                    match instruction {
                        Some(instruction) => {
                            let switch = (small.or(format).and_then(PageNumberFormat::switch))
                                .filter(|_| count || small.is_some());
                            let shown = match small {
                                Some(_) => shown.to_lowercase(),
                                None => shown,
                            };
                            let instruction = match switch {
                                Some(switch) => format!("{instruction} {switch}"),
                                None => instruction.to_owned(),
                            };
                            content.push(field(&instruction, shown.to_string()));
                        }
                        None => {
                            fixed_text(cx, function, element);
                            text_run(cx, &shown, content);
                        }
                    }
                    if let Some(suffix) = around(pattern.suffix) {
                        text_run(cx, &suffix, content);
                    }
                }
                // A deck section's number and count (#1638): a Word
                // document has no slides, so they print nothing, as in a
                // document's PDF; a handout's pages, whose slides are in
                // sections, print them in PDF alone, which the export
                // report lists.
                function @ ("section-number" | "section-count") => {
                    if has_slides(cx) {
                        omit(cx, function, element);
                    }
                }
                // The document's title and subject as Word's fields of its
                // properties, which Folio writes from the same `#doc`;
                // other fields as text (D-1331-1).
                // A slide's field (D-1638-1): a Word document shows no
                // slides, so it prints nothing, as in the PDF of a
                // document; a handout's, whose pages show slides, are
                // left out and reported.
                "field" if is_slide_field(args) => {
                    if has_slides(cx) {
                        omit(cx, "field", element);
                    }
                }
                "field" => {
                    let Some(Value::Keyword(name)) = args.first() else {
                        continue;
                    };
                    let text = crate::pipeline::doc_field(cx.db, cx.build, name.as_str());
                    match name.as_str() {
                        "title" | "subject" => {
                            let instruction = name.as_str().to_uppercase();
                            content.push(field(
                                &instruction,
                                text.map(|t| t.to_string()).unwrap_or_default(),
                            ));
                        }
                        _ => {
                            if let Some(text) = text {
                                text_run(cx, &text, content);
                            }
                        }
                    }
                }
                "piece" => {
                    let classes = match args.get(1) {
                        Some(Value::Str(classes)) => classes.as_str(),
                        _ => "",
                    };
                    // Its text and the document's fields it prints, and its
                    // drawings.
                    let held = match args.first() {
                        Some(Value::Array(items)) => items.as_slice(),
                        Some(single) => std::slice::from_ref(single),
                        None => &[],
                    };
                    let mut shown = Vec::new();
                    let mut text = EcoString::new();
                    for item in held {
                        match item {
                            Value::Str(own) => text.push_str(own),
                            Value::Call(name, inner) if name.as_str() == "field" => {
                                if is_slide_field(inner) {
                                    if has_slides(cx) {
                                        omit(cx, "piece", element);
                                    }
                                } else if let Some(Value::Keyword(name)) = inner.first() {
                                    let field =
                                        crate::pipeline::doc_field(cx.db, cx.build, name.as_str());
                                    text.push_str(&field.unwrap_or_default());
                                }
                            }
                            // A component's function in a piece is left out
                            // (D-2127-1), as a piece's runs are text.
                            Value::Call(name, _)
                                if !folio_component::is_reserved_furniture(name.as_str()) =>
                            {
                                omit_function(cx, name.as_str(), element);
                            }
                            _ => {
                                let pictures = furniture_pictures(
                                    cx, parts, footer, place.item, item, element,
                                );
                                if !pictures.is_empty() {
                                    shown.push(PieceItem::Text(std::mem::take(&mut text)));
                                    shown.extend(pictures.into_iter().map(PieceItem::Picture));
                                }
                            }
                        }
                    }
                    shown.push(PieceItem::Text(text));
                    shown.retain(|s| !matches!(s, PieceItem::Text(text) if text.is_empty()));
                    if (shown.iter())
                        .all(|s| matches!(s, PieceItem::Text(text) if text.trim().is_empty()))
                    {
                        continue;
                    }
                    let Some(piece_style) = parts.piece(footer, place.item, classes) else {
                        for item in shown {
                            match item {
                                PieceItem::Text(text) => text_run(cx, &text, content),
                                PieceItem::Picture(picture) => {
                                    content.push(Item::Inline(Inline::Picture(picture)));
                                }
                            }
                        }
                        continue;
                    };
                    content.extend(piece_items(
                        cx,
                        piece_style,
                        style,
                        shown,
                        classes,
                        place,
                        provenance,
                    ));
                }
                which @ ("first-mark" | "last-mark") => {
                    let function = if which == "first-mark" {
                        "first-mark"
                    } else {
                        "last-mark"
                    };
                    let target = match args.first() {
                        Some(Value::Keyword(name)) => Some(EcoString::from(name.as_str())),
                        Some(Value::Str(name)) => Some(name.clone()),
                        _ => None,
                    };
                    match target {
                        Some(name) => {
                            marks.push((content.len(), name, function));
                            // Its instruction and result once the styles
                            // are made.
                            content.push(field("", String::new()));
                        }
                        None => omit(cx, function, element),
                    }
                }
                // A graphic primitive (D-2058-1).
                folio_component::DRAWING_FURNITURE => {
                    let pictures =
                        furniture_pictures(cx, parts, footer, place.item, piece, element);
                    content
                        .extend((pictures.into_iter()).map(|p| Item::Inline(Inline::Picture(p))));
                }
                function => match by_class(cx, function, args, page.place) {
                    Some(ByClass::Same(text)) => {
                        if !text.is_empty() {
                            text_run(cx, &text, content);
                        }
                    }
                    Some(ByClass::Field(classes)) => {
                        let classes = classes.map(|text| match lowered {
                            true => folio_text::case::transform(
                                &text,
                                folio_text::Case::Lower,
                                lang.as_ref(),
                            ),
                            false => text.to_string(),
                        });
                        if let Some(place) = page.place {
                            let last = content_pages(cx).is_some_and(|n| n <= place.at as usize);
                            let (instruction, result) = class_field(&classes, place, last);
                            content.push(field(&instruction, result));
                        }
                    }
                    None => omit_function(cx, function, element),
                },
            },
            _ => {}
        }
    }
}

/// Whether the pages of section `plan` surely print a header or a footer
/// of the document's own, so that Word takes none from a template.
fn prints_part(
    cx: &Cx<'_>,
    styled: &Styled,
    plan: &Plan,
    header: bool,
    before: Option<u32>,
    numbers: &SectionNumbers,
) -> bool {
    let props = &*styled.properties;
    let master = styled.master(plan.master.as_deref(), false, false);
    let (style, items) = match header {
        true => (&master.header, &master.parts.header),
        false => (&master.footer, &master.parts.footer),
    };
    let place = before.map(|before| WordPage {
        before,
        at: 1,
        format: numbers.word.format,
        left: Some(false),
    });
    let prints = |piece: &Value| match piece {
        Value::Str(text) => !text.trim().is_empty(),
        Value::Call(name, args) => match name.as_str() {
            "page-number" | "page-count" => numbers.pattern.is_some(),
            name if folio_component::is_reserved_furniture(name) => false,
            name => match by_class(cx, name, args, place) {
                Some(ByClass::Same(text)) => !text.trim().is_empty(),
                Some(ByClass::Field(_)) => true,
                None => false,
            },
        },
        _ => false,
    };
    (std::iter::once(style).chain(items.iter())).any(|style| {
        match style.value(props, props.builtin("content")) {
            Some(Value::Array(pieces)) => pieces.iter().any(prints),
            Some(single) => prints(single),
            None => false,
        }
    })
}

/// What a component's furniture function prints on each class of page.
enum ByClass {
    /// The same on every page.
    Same(EcoString),
    /// On a right-hand page, on one that is the last, on a left-hand page
    /// and on one that is the last.
    Field([EcoString; 4]),
}

/// What the furniture function `function` prints on each class of the pages
/// at `place`, for an easy-to-edit document (D-1027-1): `None` where it
/// does not say that its text depends on the class alone, where it prints
/// pieces, and where Word's fields do not give the class.
fn by_class(
    cx: &Cx<'_>,
    function: &str,
    args: &[Value],
    place: Option<WordPage>,
) -> Option<ByClass> {
    cx.plain.as_ref()?;
    let project = cx.build.project(cx.db);
    let namespace = folio_core::component::furniture_namespace(args);
    let host = folio_core::db::component_host(cx.db, project).as_ref()?;
    let (component, _) = (host.components())
        .filter(|c| namespace.is_none_or(|n| &c.manifest.namespace() == n))
        .find_map(|c| {
            let declared = &c.declarations.furniture;
            let decl = declared.iter().find(|f| f.name.as_str() == function)?;
            Some((c, decl))
        })
        .filter(|(_, decl)| decl.page_class)?;
    let lang = super::language(cx.db, cx.build, cx.sections.styled);
    let text = |left: bool, last: bool| {
        let page = PageView::new(1 + usize::from(left), left, Default::default())
            .with_last(last)
            .with_lang(lang.as_str());
        let runs =
            folio_core::package::component_furniture(cx.db, project, component, function, &page);
        // As layout sets them, parted by spaces.
        let mut text = EcoString::new();
        for (run, piece) in runs.unwrap_or_default() {
            if piece.is_some() {
                return None;
            }
            if !text.is_empty() {
                text.push(' ');
            }
            text.push_str(&run);
        }
        Some(text)
    };
    let mut classes = [
        text(false, false)?,
        text(false, true)?,
        text(true, false)?,
        text(true, true)?,
    ];
    // The pages of one side print nothing of the other's.
    match place.and_then(|place| place.left) {
        Some(true) => {
            classes[0] = classes[2].clone();
            classes[1] = classes[3].clone();
        }
        Some(false) => {
            classes[2] = classes[0].clone();
            classes[3] = classes[1].clone();
        }
        None => {}
    }
    if classes.iter().all(|text| *text == classes[0]) {
        let [text, ..] = classes;
        return Some(ByClass::Same(text));
    }
    place.map(|_| ByClass::Field(classes))
}

/// The instruction and the cached result of the field that prints the text
/// of a page's class, of those [`ByClass::Field`] gives, the result that of
/// the page at `place`, which is the `last` or not: `IF` fields that compare the page's place with
/// `NUMPAGES`, and with twice its half for its side. Not with `MOD`, whose
/// arguments are parted by the list separator of the reader's Windows.
fn class_field(classes: &[String; 4], place: WordPage, last: bool) -> (String, String) {
    let number = nested(match place.format {
        PageNumberFormat::Decimal => "PAGE",
        _ => "PAGE \\* Arabic",
    });
    let at = match place.before {
        0 => number,
        before => nested(&format!("= {number} + {before}")),
    };
    let [right, right_last, left, left_last] = classes;
    let side = |text: &str, last: &str| match text == last {
        true => quoted(text),
        false => nested(&format!(
            "IF {at} < {} {} {}",
            nested("NUMPAGES"),
            quoted(text),
            quoted(last)
        )),
    };
    let instruction = match (right, right_last) == (left, left_last) {
        true => side(right, right_last),
        false => nested(&format!(
            "IF {at} = {} {} {}",
            nested(&format!("= 2 * INT({at} / 2)")),
            side(left, left_last),
            side(right, right_last),
        )),
    };
    let instruction = instruction
        .strip_prefix(NESTED_START)
        .and_then(|i| i.strip_suffix(NESTED_END))
        .unwrap_or(&instruction);
    let is_left = place.at.is_multiple_of(2);
    let result = &classes[2 * usize::from(is_left) + usize::from(last)];
    (instruction.trim().to_owned(), result.clone())
}

/// Leaves out a component's furniture function, with an entry in the export
/// report and, once per build, a warning.
fn omit_function(cx: &mut Cx<'_>, function: &str, element: &str) {
    omit(cx, function, element);
    if cx.warned.insert("furniture") {
        warn_unsupported(
            cx.db,
            cx.build,
            "Word leaves out the page furniture of components that its fields \
             cannot print, such as `continuation-note()`",
        );
    }
}

/// Whether a `field(..)` call's arguments name a field of the slide
/// (D-1638-1).
fn is_slide_field(args: &[Value]) -> bool {
    matches!(args.get(1), Some(Value::Keyword(of)) if of.as_str() == "slide")
}

/// Whether the build is a handout, whose pages show slides (SPEC §10.4).
fn has_slides(cx: &Cx<'_>) -> bool {
    folio_core::pipeline::select(cx.db, cx.build)
        .as_ref()
        .is_some_and(|s| {
            folio_core::variants::select::is_handout(&s.styled.properties, &s.styled.root)
        })
}

/// A piece of furniture (D-1331-1): its text in a character style by the
/// piece's export name, or else its classes, with its border around the
/// run. Word has one border for a run's four sides and no padding above
/// and below it, nor rounded corners or a fill, which the export report
/// lists. A drawing in it is a picture between its runs, in the same
/// border.
fn piece_items(
    cx: &mut Cx<'_>,
    piece: &ComputedStyle,
    around: &ComputedStyle,
    shown: Vec<PieceItem>,
    classes: &str,
    place: &Place<'_>,
    provenance: ProvenanceId,
) -> Vec<Item> {
    let props = cx.props;
    let own = styles::complete_run(&styles::run_format(props, piece, &cx.refs), &cx.defaults);
    let outer = styles::complete_run(&styles::run_format(props, around, &cx.refs), &cx.defaults);
    let mut signature = styles::run_diff(&own, &outer);
    signature.vert = None;
    let name = match piece.value(props, props.builtin("export-name")) {
        Some(Value::Str(name)) if !name.is_empty() => name.to_string(),
        _ => match classes.split_whitespace().next() {
            Some(class) => class.to_owned(),
            None => "Piece".to_owned(),
        },
    };
    let element = format!("{} piece", place.element);
    let boxed =
        folio_core::layout::BlockBox::for_office(piece, props, folio_syntax::Span::detached());
    let stroke = [
        &boxed.border.left,
        &boxed.border.top,
        &boxed.border.right,
        &boxed.border.bottom,
    ]
    .into_iter()
    .find_map(Option::as_ref);
    let border = stroke.map(|stroke| {
        let folio_component::Paint::Solid(color) = &stroke.paint;
        FrameSide {
            border: Border {
                width: (stroke.thickness.to_pt() * 8.0).round().clamp(2.0, 96.0) as u32,
                color: Rgb(color.r, color.g, color.b),
                style: LineStyle::Single,
            },
            space: boxed.padding.left.to_pt().round().clamp(0.0, 31.0) as u32,
        }
    });
    // What Word's run border cannot say.
    let pad = &boxed.padding;
    if !(pad.top.is_zero() && pad.bottom.is_zero()) || pad.left != pad.right {
        omit(cx, "padding", &element);
    }
    if boxed.radius.iter().any(|r| !r.is_zero()) {
        omit(cx, "border-radius", &element);
    }
    if boxed.background.is_some() {
        omit(cx, "background", &element);
    }
    let sides = [
        &boxed.border.top,
        &boxed.border.right,
        &boxed.border.bottom,
        &boxed.border.left,
    ];
    if sides.iter().any(|s| s.as_ref() != stroke) || stroke.is_some_and(|s| s.dash.is_some()) {
        omit(cx, "border", &element);
    }
    // The border is the character style's, as the rest of its look.
    signature.border = border;
    let character = cx.styles.character_unplaced(&name, signature);
    let format = RunFormat { border, ..own };
    shown
        .into_iter()
        .map(|item| match item {
            PieceItem::Text(text) => Item::Styled {
                run: Run {
                    text: text.into(),
                    format: format.clone(),
                    provenance,
                },
                math: None,
                character: Some(character),
                mask: 0,
                otherwise: DirectReason::NoStyleEquivalent,
                element: element.clone(),
            },
            PieceItem::Picture(picture) => Item::Inline(Inline::FormattedPicture(
                picture,
                RunFormat {
                    border,
                    ..RunFormat::default()
                },
            )),
        })
        .collect()
}

/// What a piece of furniture holds in Word: its text, or a drawing in it.
enum PieceItem {
    Text(EcoString),
    Picture(folio_ooxml::content::Picture),
}

/// The drawings that start at `value`, a graphic primitive of a header's or
/// footer's `content`, as pictures in its line, decoration without a
/// description (D-2058-1).
fn furniture_pictures(
    cx: &mut Cx<'_>,
    parts: &FurnitureParts,
    footer: bool,
    item: Option<usize>,
    value: &Value,
    element: &str,
) -> Vec<folio_ooxml::content::Picture> {
    let place = match value {
        Value::Call(name, args) if name.as_str() == folio_component::DRAWING_FURNITURE => {
            match args.first() {
                Some(Value::Int(n)) => usize::try_from(*n).ok(),
                _ => None,
            }
        }
        _ => None,
    };
    let Some(place) = place else {
        return Vec::new();
    };
    let mut out = Vec::new();
    for drawing in parts.drawings(footer, item, place) {
        let Some(drawn) = folio_core::layout::drawn_furniture(cx.db, cx.build, drawing) else {
            continue;
        };
        let (span, location) = (drawn.drawing.items.first())
            .map_or((folio_syntax::Span::detached(), Location::DETACHED), |i| {
                (i.provenance.span, i.provenance.location)
            });
        let provenance = cx.id(span, location);
        match cx.render.export(&drawn.fragment(), "", provenance) {
            Some(picture) => out.push(picture),
            None => omit(cx, "drawing", element),
        }
    }
    out
}

/// Trims furniture as Folio prints it, where text beside a function that
/// prints nothing is not printed at the edge of the line, and drops empty
/// runs and the tabs that nothing follows. Whether nothing is left.
fn tidy(content: &mut Vec<Inline>) -> bool {
    if let Some(Inline::Run(run)) = content.first_mut() {
        run.text = run.text.trim_start().to_owned();
    }
    if let Some(Inline::Run(run)) = content.last_mut() {
        run.text = run.text.trim_end().to_owned();
    }
    content.retain(|inline| !matches!(inline, Inline::Run(run) if run.text.is_empty()));
    while matches!(content.last(), Some(Inline::PositionTab(_))) {
        content.pop();
        if let Some(Inline::Run(run)) = content.last_mut() {
            run.text = run.text.trim_end().to_owned();
        }
        content.retain(|inline| !matches!(inline, Inline::Run(run) if run.text.is_empty()));
    }
    content.is_empty()
}

/// [`tidy`] on a draft's items, before their runs are made.
fn tidy_items(content: &mut Vec<Item>) -> bool {
    fn text(item: &mut Item) -> Option<&mut String> {
        match item {
            Item::Inline(Inline::Run(run)) | Item::Styled { run, .. } => Some(&mut run.text),
            _ => None,
        }
    }
    let empty = |item: &Item| matches!(item, Item::Inline(Inline::Run(run)) | Item::Styled { run, .. } if run.text.is_empty());
    if let Some(t) = content.first_mut().and_then(text) {
        *t = t.trim_start().to_owned();
    }
    loop {
        if let Some(t) = content.last_mut().and_then(text) {
            *t = t.trim_end().to_owned();
        }
        content.retain(|item| !empty(item));
        if !matches!(content.last(), Some(Item::Inline(Inline::PositionTab(_)))) {
            break;
        }
        content.pop();
    }
    content.is_empty()
}

/// The paragraph of a block of the body; a table's is an empty paragraph
/// in `Normal`, which is no running mark's.
fn paragraph_of(block: &Block) -> &Paragraph {
    static TABLE: std::sync::LazyLock<Paragraph> = std::sync::LazyLock::new(Paragraph::default);
    match block {
        Block::Paragraph(paragraph) => paragraph,
        Block::Table(_) => &TABLE,
    }
}

/// The `STYLEREF` field that prints the first or last running mark of
/// element `name` on the page: where the first paragraphs of the blocks
/// that set its marks share a style that no other paragraph of the body
/// has. `None` where they do not, or no block sets one.
fn style_ref(
    cx: &Cx<'_>,
    body: &[Block],
    styles: &[ParagraphStyle],
    name: &str,
    last: bool,
) -> Option<Field> {
    let blocks = &cx.sections.block_of;
    let firsts: Vec<usize> = cx
        .sections
        .marks
        .iter()
        .filter(|(block, ..)| is_of(block, name))
        .filter_map(|(_, draft)| blocks.get(*draft).copied())
        .filter(|&b| b < body.len())
        .collect();
    let first = paragraph_of(&body[*firsts.first()?]);
    let style = &first.style;
    // Body text is never a mark's alone.
    if style == "Normal"
        || firsts
            .iter()
            .any(|&b| paragraph_of(&body[b]).style != *style)
    {
        return None;
    }
    let only_marks = body
        .iter()
        .enumerate()
        .all(|(i, b)| paragraph_of(b).style != *style || firsts.contains(&i));
    if !only_marks {
        return None;
    }
    let style_name = styles
        .iter()
        .find(|s| s.id == *style)
        .map(|s| s.name.clone())
        .or_else(|| BuiltinStyle::from_id(style).map(BuiltinStyle::name))
        // A field's argument cannot hold a quotation mark, and a
        // backslash in it escapes what follows.
        .filter(|name| !name.contains(['"', '\\']))?;
    // The first mark's text, which Word shows until it updates the field.
    let mut result = String::new();
    let mut provenance: Option<ProvenanceId> = None;
    for inline in &first.content {
        match inline {
            Inline::Run(run) => {
                result.push_str(&run.text);
                provenance.get_or_insert(run.provenance);
            }
            // An inline formula as its reading, as the core's mark gives
            // it, since a field's cached result is text (D-1031-1); a
            // display is no mark's text, as in the core.
            Inline::Math(math) if !math.display => {
                result.push_str(&math.formula.reading(&math.number).to_string());
                provenance.get_or_insert(math.provenance);
            }
            _ => {}
        }
    }
    // Spaces made one and object characters left out, as the core's
    // mark text has them.
    let result = {
        let breakable = |c: char| {
            c.is_whitespace() && !matches!(c, '\u{a0}' | '\u{2007}' | '\u{202f}' | '\u{2060}')
        };
        let mut out = String::new();
        let mut space = false;
        for c in result.chars().filter(|&c| c != folio_text::OBJECT) {
            if breakable(c) {
                space = !out.is_empty();
            } else {
                if space {
                    out.push(' ');
                    space = false;
                }
                out.push(c);
            }
        }
        out
    };
    let switch = if last { " \\l" } else { "" };
    Some(Field {
        instruction: format!("STYLEREF \"{style_name}\"{switch}"),
        result,
        format: RunFormat::default(),
        provenance: provenance?,
    })
}

/// The furniture drafts made so far, by their content, look and page
/// number: each its draft, or `None` where it prints nothing.
pub(super) type Looks = Vec<(
    (
        &'static str,
        Value,
        RunFormat,
        ParagraphFormat,
        ParagraphFormat,
        Numbered,
        FurnitureParts,
    ),
    Option<usize>,
)>;
