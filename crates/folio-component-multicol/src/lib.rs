//! The multicol component of Folio (SPEC §13.2): column sets, laid out
//! through the layout container interface (§3.3).
//!
//! It adds, in the namespace `multicol`, the properties
//!
//! - `columns` (`auto | int`, initially `auto`): the container trigger. An
//!   element whose `columns` is a number opens a column set at its position,
//!   which may start mid-page below single-column material, and the set
//!   ends at the element's end;
//! - `column-gap` (`normal | length`, initially `normal`, which is `1em`):
//!   the space between columns;
//! - `column-rule` (a border, as `0.4pt solid $rule` writes it, initially
//!   `none`): a line drawn in the middle of each gap between two columns
//!   that hold content, as decoration (an artifact in PDF);
//! - `column-fill` (`balance | auto`, initially `balance`): `balance`
//!   balances the columns of a set where it ends, `auto` fills them in
//!   order;
//! - `column-span` (`none | all`, initially `none`): `all` sets a block
//!   across the columns of its set, splitting the set into segments; a
//!   float takes no `column-span`, and one that spans the columns is
//!   written with `placement: auto` and `float-area: page` (D-1127-1 = C);
//! - `footnote-columns` (`page | per-column`, initially `page`): with
//!   `per-column`, the notes anchored in a column are set at the foot of
//!   that column rather than at the foot of the page;
//! - `balance-weight` (a number, initially `1`): how much the balancer
//!   prefers equal columns to fewer awkward breaks (SPEC §16.1): the cost
//!   of a line of unevenness, against the core's break costs, where a widow
//!   or an orphan costs 150;
//! - `column-min-lines` (a whole number, initially `1`): a set whose
//!   balanced columns would all be shorter than this many lines is set as
//!   one column across the set's width.
//!
//! The container ([`ColumnSet`]) fills the columns of a region in order,
//! each through [`LayoutCx::flow_into`], the first at the start of the
//! set's lines (on the right in a language written right to left), and
//! breaks the set where its last column is full; the state it resumes from
//! records where the child flow continues and the column it continues in.
//! Where the set ends in a region, it is balanced: a binary search finds
//! the shortest columns that hold the rest, and of the layouts tried within
//! a line of the shortest the cheapest wins. On a baseline grid, columns
//! that then end a line apart are made level where the core finds a space
//! to widen by a line or a paragraph to set a line longer
//! ([`LayoutCx::stretches`]). A block with `column-span:
//! all` ends the columns of a segment, found by looking ahead at the
//! blocks of the flow ([`LayoutCx::peek`]); the segment above it is
//! balanced ([`LayoutCx::flow_into_before`]), the block is set across the
//! set's width ([`LayoutCx::flow_block`]), and a new segment opens below
//! it. The state it resumes from records the segment and the column, and
//! whether the set is short, one column.
//!
//! The component depends only on `folio-component` (SPEC §2.2), and is
//! versioned with the compiler.

#![forbid(unsafe_code)]

use ecow::{EcoString, EcoVec};
use folio_component::{
    Abs, BlockPeek, ChildFlow, Color, Component, ComponentManifest, ComponentName, ContainerDecl,
    ContainerResult, ContainerState, Dash, Declarations, Em, FloatArea, FloatEdge, FlowPosition,
    FlowStretch, Fragment, FragmentItem, LayoutContainer, LayoutCx, LineCap, Name, OfficeColumns,
    Path, Point, PropertyDecl, PropertyType, Regions, Shape, Size, Stroke, Target, Value,
};

/// The component's name, which is also its namespace.
pub const NAME: &str = "multicol";

/// The name of the column set container.
pub const CONTAINER: &str = "column-set";

/// The most columns a set has: a larger `columns` sets this many.
pub const MAX_COLUMNS: i64 = 32;

/// The default stylesheet.
const SHEET: &str = include_str!("multicol.fsty");

/// The multicol component: register it in a world's registry to lay out
/// column sets. It is first-party, registered by default.
#[derive(Debug, Default, Copy, Clone)]
pub struct Multicol {
    set: ColumnSet,
}

impl Multicol {
    /// The multicol component.
    pub fn new() -> Self {
        Self::default()
    }
}

fn name(text: &str) -> Name {
    Name::new(text).expect("the multicol component's names are identifiers")
}

fn keywords(words: &[&str]) -> PropertyType {
    PropertyType::Keyword(words.iter().map(|w| name(w)).collect())
}

fn keyword(word: &str) -> Value {
    Value::Keyword(name(word))
}

/// The component's properties, with their types and initial values: CSS
/// multicol's where it has the property (SPEC §13.2).
pub fn properties() -> EcoVec<PropertyDecl> {
    EcoVec::from([
        PropertyDecl::new(
            name("columns"),
            PropertyType::AnyOf(EcoVec::from([PropertyType::Auto, PropertyType::Int])),
            Value::Auto,
        ),
        // CSS's `normal`, 1em, as a keyword: a computed `1em` is a length
        // in points, which would differ from the initial value on every
        // block, so that every block would seem to set it (#1197).
        PropertyDecl::new(
            name("column-gap"),
            PropertyType::AnyOf(EcoVec::from([keywords(&["normal"]), PropertyType::Length])),
            keyword("normal"),
        ),
        PropertyDecl::new(name("column-rule"), rule_type(), Value::None),
        PropertyDecl::new(
            name("column-fill"),
            PropertyType::AnyOf(EcoVec::from([keywords(&["balance"]), PropertyType::Auto])),
            keyword("balance"),
        ),
        // A float is placed by the core, not in the set's columns: one that
        // spans them stands at the top or foot of the page (D-1127-1 = C).
        PropertyDecl::new(
            name("column-span"),
            PropertyType::AnyOf(EcoVec::from([PropertyType::None, keywords(&["all"])])),
            Value::None,
        )
        .with_float_hint(
            "a float that spans a set's columns, such as a figure, runs across the body at \
             the top or foot of the page: give it `placement: auto` and `float-area: page`",
        ),
        PropertyDecl::new(
            name("footnote-columns"),
            keywords(&["page", "per-column"]),
            keyword("page"),
        ),
        PropertyDecl::new(name("balance-weight"), PropertyType::Number, Value::Int(1)),
        PropertyDecl::new(name("column-min-lines"), PropertyType::Int, Value::Int(1)),
    ])
}

/// The type of `column-rule`: a border as `border` writes it, `none` or
/// a width, a style and a colour, each optional, in any order.
fn rule_type() -> PropertyType {
    let part = || {
        PropertyType::AnyOf(EcoVec::from([
            PropertyType::Length,
            PropertyType::Color,
            keywords(&["solid", "dashed", "dotted"]),
        ]))
    };
    PropertyType::AnyOf(EcoVec::from([
        PropertyType::None,
        part(),
        PropertyType::List(Box::new(part())),
    ]))
}

impl Component for Multicol {
    fn manifest(&self) -> ComponentManifest {
        let version = semver::Version::parse(env!("CARGO_PKG_VERSION"))
            .expect("the crate's version is semver");
        ComponentManifest::new(
            ComponentName::new(NAME).expect("`multicol` is a component name"),
            version,
            [Target::Pdf],
        )
    }

    fn declarations(&self) -> Declarations {
        let mut declarations = Declarations::new();
        declarations.properties = properties();
        // Word and PowerPoint set a column set as columns of their own
        // (SPEC §13.2): `columns`, `column-gap` and `column-rule`, with
        // `column-span: all` across them; they cannot fill columns in
        // order or keep notes under each column.
        let office = OfficeColumns::new(name("columns"))
            .with_gap(name("column-gap"))
            .with_rule(name("column-rule"))
            .with_span(name("column-span"))
            .with_in_order(name("column-fill"), name("auto"))
            .with_unexpressed(name("column-fill"), name("auto"))
            .with_unexpressed(name("footnote-columns"), name("per-column"));
        declarations.containers =
            EcoVec::from([
                ContainerDecl::new(name(CONTAINER), name("columns")).with_office_columns(office)
            ]);
        declarations.stylesheet = Some(EcoString::from(SHEET));
        declarations
    }

    fn layout_container(&self, name: &str) -> Option<&dyn LayoutContainer> {
        (name == CONTAINER).then_some(&self.set as &dyn LayoutContainer)
    }
}

/// The column set container (SPEC §13.2): `columns` columns side by side,
/// as wide as the region allows with `column-gap` between them, filled in
/// order.
#[derive(Debug, Default, Copy, Clone)]
pub struct ColumnSet;

/// The geometry of a set in a region.
#[derive(Debug, Copy, Clone)]
struct Geometry {
    /// How many columns.
    count: usize,
    /// How wide each column is.
    column: Abs,
    /// The space between two columns.
    gap: Abs,
    /// How wide the region is.
    width: Abs,
    /// Whether the columns run from right to left, as the set's language
    /// writes.
    rtl: bool,
}

/// The geometry of the set of `flow` in the region of `regions`: as many
/// of the columns asked for as the region holds with a gap between each
/// two, so that none starts past its right edge.
fn geometry(flow: &ChildFlow, regions: &Regions, cx: &dyn LayoutCx) -> Geometry {
    geometry_in(flow, regions.size.width, cx)
}

/// The geometry of the set of `flow` in a region `width` wide.
fn geometry_in(flow: &ChildFlow, width: Abs, cx: &dyn LayoutCx) -> Geometry {
    let count = match flow.trigger {
        Value::Int(n) => n.clamp(1, MAX_COLUMNS) as usize,
        _ => 1,
    };
    let gap = length(cx, flow, "column-gap").unwrap_or_else(|| em(cx, flow, Em::new(1.0)));
    let gap = gap.max(Abs::zero());
    let mut count = count;
    while count > 1 && gap * (count - 1) as f64 >= width {
        count -= 1;
    }
    let column = ((width - gap * (count - 1) as f64) / count as f64).max(Abs::zero());
    let rtl = matches!(cx.value(flow, "lang"), Some(Value::Str(tag)) if right_to_left(&tag));
    Geometry {
        count,
        column,
        gap,
        width,
        rtl,
    }
}

impl Geometry {
    /// One column across the region.
    fn one_column(self) -> Self {
        Self {
            count: 1,
            column: self.width,
            ..self
        }
    }

    /// Where column `i` starts, from the left of the region: the first
    /// column at the start of the set's lines, on the left in a language
    /// written left to right and on the right in one written right to
    /// left.
    fn x(&self, i: usize) -> Abs {
        let from_start = (self.column + self.gap) * i as f64;
        if self.rtl {
            self.width - self.column - from_start
        } else {
            from_start
        }
    }

    /// The middle of the gap before column `i`, from the left of the
    /// region.
    fn gap_middle(&self, i: usize) -> Abs {
        if self.rtl {
            self.x(i) + self.column + self.gap / 2.0
        } else {
            self.x(i) - self.gap / 2.0
        }
    }
}

/// Whether a language tag names a language written right to left: the
/// languages the core sets right to left (`folio_text::Lang::dir`).
fn right_to_left(tag: &str) -> bool {
    let language = tag.split(['-', '_']).next().unwrap_or("");
    matches!(
        language.to_ascii_lowercase().as_str(),
        "ar" | "arc" | "ckb" | "dv" | "fa" | "he" | "ks" | "ps" | "sd" | "ug" | "ur" | "yi"
    )
}

impl LayoutContainer for ColumnSet {
    /// The width of a column, where the set's paragraphs are broken when
    /// its flow is built (#1679); blocks that span the columns are set
    /// across them all the same.
    fn flow_width(&self, flow: &ChildFlow, width: Abs, cx: &dyn LayoutCx) -> Option<Abs> {
        let geometry = geometry_in(flow, width, cx);
        (geometry.count > 1).then_some(geometry.column)
    }

    /// The top and foot of each column, where a float of the set whose
    /// `float-area` is `container` stands at its column's width (SPEC §3.3,
    /// §7.5, §13.2), here where it fits or at its column's top or foot, and
    /// counts toward its column's height in balancing. The core reads the
    /// edges the areas stand at and places each float in the region
    /// [`LayoutCx::flow_into`] fills, a column; the strips stand where
    /// `layout` sets the columns.
    fn float_areas(
        &self,
        flow: &ChildFlow,
        regions: &Regions,
        cx: &dyn LayoutCx,
    ) -> EcoVec<FloatArea> {
        let geometry = geometry(flow, regions, cx);
        let mut areas = EcoVec::new();
        for i in 0..geometry.count {
            let x = geometry.x(i);
            areas.push(FloatArea::new(x, geometry.column, FloatEdge::Top));
            areas.push(FloatArea::new(x, geometry.column, FloatEdge::Bottom));
        }
        areas
    }

    fn layout(
        &self,
        flow: &ChildFlow,
        regions: &Regions,
        resume: Option<&ContainerState>,
        cx: &mut dyn LayoutCx,
    ) -> ContainerResult {
        let geometry = geometry(flow, regions, &*cx);
        let width = geometry.width;
        let auto = matches!(cx.value(flow, "column-fill"), Some(Value::Auto));
        let weight = match cx.value(flow, "balance-weight") {
            Some(Value::Int(n)) => n as f64,
            Some(Value::Number(n)) => n.get(),
            _ => 1.0,
        }
        .max(0.0);
        let line = Line {
            estimate: line_height(cx, flow),
            leading: leading(cx, flow),
        };
        let font_size = font_size(cx, flow);
        let rule = cx
            .value(flow, "column-rule")
            .and_then(|value| stroke(&value, font_size));
        let mut at = resume.and_then(|r| r.positions.first().cloned());
        let mut segment = resume.and_then(|r| r.data.first().copied()).unwrap_or(0);
        let step = regions.baseline_grid.filter(|s| *s > Abs::zero());
        let grid = step.map(|step| (step, regions.grid_offset));
        // Whether the set is short is decided where it starts, for all of
        // it, wherever its pages break.
        let short = match resume {
            Some(resume) => resume.data.get(1) == Some(&1),
            None => is_short(cx, flow, geometry, regions, grid, line, weight),
        };
        // Asked for only now: notes are no lines of the columns above them.
        if matches!(cx.value(flow, "footnote-columns"), Some(Value::Keyword(k)) if k.as_str() == "per-column")
        {
            cx.notes_in_regions();
        }
        let geometry = if short {
            geometry.one_column()
        } else {
            geometry
        };
        let mut set = Fragment::new(Size::new(width, Abs::zero())).with_location(flow.location);
        if short {
            set = set.with_one_column();
        }
        let mut y = Abs::zero();
        // Whether anything is placed in the region yet: the first part of
        // a fresh region must take something.
        let mut any = false;
        let resume_at = |at: Option<FlowPosition>, segment: i64| {
            ContainerState::new(
                at.into_iter().collect(),
                EcoVec::from([segment, i64::from(short)]),
            )
        };
        loop {
            // Where the set ends if nothing more goes in the region.
            let foot = y;
            // On a baseline grid, each part after the first starts a whole
            // number of grid lines below the set's top, where the core sets
            // its lines on the grid as it stands from the set's top.
            if let Some(step) = step
                && any
            {
                y = step * (y.to_pt() / step.to_pt() - 1e-9).ceil().max(0.0);
            }
            let room = (regions.size.height - y).max(Abs::zero());
            let force = regions.must_progress && !any;
            // At, or inside, a block that spans the columns: across them. In
            // one column, it is a block as any other.
            let block = match short {
                true => None,
                false => cx.peek(flow, at.as_ref()).filter(spans),
            };
            if let Some(block) = block {
                let piece = cx.flow_block(flow, at.as_ref(), Size::new(width, room), force);
                // A block that spans the columns is not broken below what
                // the region holds already: where it does not fit whole, it
                // moves to the next region, as an unbreakable block does.
                // Only at a region's top does it break.
                let broken = piece.next.is_some()
                    && cx
                        .peek(flow, piece.next.as_ref())
                        .is_some_and(|b| spans(&b) && !b.here);
                if piece.empty || (any && block.here && broken) {
                    // It does not fit below what the region holds: the set
                    // breaks before it, as before an unbreakable block.
                    if !any {
                        return ContainerResult::NoFit;
                    }
                    break_set(&mut set, foot);
                    return ContainerResult::Break {
                        fragment: set,
                        resume: resume_at(at, segment),
                    };
                }
                // As a group, the part the core laid out, so that the core
                // finds its lines, floats and notes in the set.
                if !any {
                    set.first_baseline = y + piece.fragment.first_baseline;
                }
                set.last_baseline = y + piece.fragment.last_baseline;
                let height = piece.fragment.size.height;
                set.push_fragment(Point::new(Abs::zero(), y), piece.fragment);
                any = true;
                y += height;
                at = piece.next;
                if at.is_none() {
                    break;
                }
                // Broken inside it, it continues in the next region.
                if cx
                    .peek(flow, at.as_ref())
                    .is_some_and(|b| spans(&b) && !b.here)
                {
                    break_set(&mut set, y);
                    return ContainerResult::Break {
                        fragment: set,
                        resume: resume_at(at, segment),
                    };
                }
                segment += 1;
                continue;
            }
            // A segment of columns, up to the next block that spans them or
            // the end of the flow.
            let run = Run {
                flow,
                geometry,
                before: match short {
                    true => None,
                    false => next_span(cx, flow, at.as_ref()),
                },
            };
            let Some(mut filled) = fill(cx, &run, at.clone(), room, force) else {
                if !any {
                    return ContainerResult::NoFit;
                }
                break_set(&mut set, foot);
                return ContainerResult::Break {
                    fragment: set,
                    resume: resume_at(at, segment),
                };
            };
            // A segment that ends in the region is balanced: always above a
            // block that spans the columns, and at the set's end unless the
            // set is filled in order.
            // A short set's one column is as short as it can be already, but
            // where it reaches the region's foot, as one with a float or
            // notes there does.
            let full = filled.fragment.size.height >= room - Abs::pt(0.5);
            let uneven = geometry.count > 1 || (short && full);
            if filled.ended && uneven && (run.before.is_some() || !auto || short) {
                // The segment starts on a grid line from the set's top, so the
                // grid stands from its top as from the set's.
                filled = balance(cx, &run, at.clone(), grid, filled, line, weight);
                if let Some(step) = step.filter(|_| !cx.keeps_width()) {
                    filled = level(cx, &run, at.clone(), filled, step);
                }
            }
            let part = filled.finish(flow, geometry, rule.clone());
            if !filled.feet.is_empty() {
                place(&mut set, &part, y, !any);
                any = true;
            }
            y += part.size.height;
            at = filled.next.clone();
            if !filled.ended {
                // The last column is full: the set continues in the first
                // column of the next region.
                break_set(&mut set, y);
                return ContainerResult::Break {
                    fragment: set,
                    resume: resume_at(at, segment),
                };
            }
            if at.is_none() {
                break;
            }
        }
        set.size.height = y;
        ContainerResult::Done(set)
    }
}

/// Whether the set of `flow` is short (`column-min-lines`, D-1344-1): the
/// balanced columns of each of its segments, in a region tall enough for
/// them, are all shorter than that many lines. A set with a forced
/// break in it, such as a column break, is not: it asks for its columns.
///
/// Each segment is laid out only as far as columns of about that many
/// lines go, so a long set costs no more than a short one.
fn is_short(
    cx: &mut dyn LayoutCx,
    flow: &ChildFlow,
    geometry: Geometry,
    regions: &Regions,
    grid: Option<(Abs, Abs)>,
    line: Line,
    weight: f64,
) -> bool {
    let least = match cx.value(flow, "column-min-lines") {
        Some(Value::Int(n)) => n.min(MAX_MIN_LINES),
        _ => 1,
    };
    // Text whose lines were counted in columns keeps them.
    if least <= 1 || geometry.count <= 1 || cx.keeps_width() {
        return false;
    }
    let step = grid.map(|(step, _)| step);
    // Room for lines twice as tall as the set's own text.
    let tall = |line: Abs| line * (2 * (least + 1)) as f64;
    let probe = tall(line.estimate.max(step.unwrap_or_default()));
    let mut at: Option<FlowPosition> = None;
    let mut any = false;
    while let Some(block) = cx.peek(flow, at.as_ref()) {
        if spans(&block) {
            at = Some(block.end);
            continue;
        }
        let run = Run {
            flow,
            geometry,
            before: next_span(cx, flow, at.as_ref()),
        };
        let Some(mut filled) = fill(cx, &run, at.clone(), probe, false) else {
            return false;
        };
        // Its text's lines may be further apart than the set's own.
        let apart = tall(line.pitch(filled.last_line, filled.last_leading, step));
        if !filled.ended && apart > probe {
            let Some(again) = fill(cx, &run, at.clone(), apart, false) else {
                return false;
            };
            filled = again;
        }
        if !filled.ended {
            return false;
        }
        let filled = balance(cx, &run, at.clone(), grid, filled, line, weight);
        // How far its columns reach below their first baseline: a set on a
        // grid may stand up to a line of it below its top. Columns of `n`
        // lines reach `n - 1` lines and a descent below it.
        let last = match filled.last_line {
            l if l > Abs::zero() => l,
            _ => (line.estimate - line.leading).max(Abs::zero()),
        };
        // What stands above a first baseline further down, such as a
        // picture, counts.
        let top = (filled.fragment.first_baseline).min(last + step.unwrap_or_default());
        let below = filled.text - top;
        if below >= line.pitch(last, filled.last_leading, step) * (least - 1) as f64 {
            return false;
        }
        any = true;
        at = filled.next;
        if at.is_none() {
            break;
        }
    }
    // One column with room for any set, whose blocks across the columns may
    // be many pages long, ends before the set does only at a forced break.
    let whole = regions.full.max(regions.size.height) * 10_000.0;
    let one = Run {
        flow,
        geometry: geometry.one_column(),
        before: None,
    };
    any && fill(cx, &one, None, whole, false).is_some_and(|f| f.ended)
}

/// Whether a block spans the columns of its set: `column-span: all`.
fn spans(block: &BlockPeek) -> bool {
    matches!(block.value("column-span"), Some(Value::Keyword(k)) if k.as_str() == "all")
}

/// Where the next block that spans the columns starts, from `at`, by what
/// the core tells of the blocks ahead (D-1126-1 = B).
fn next_span(
    cx: &mut dyn LayoutCx,
    flow: &ChildFlow,
    at: Option<&FlowPosition>,
) -> Option<FlowPosition> {
    let mut at = at.cloned();
    loop {
        let block = cx.peek(flow, at.as_ref())?;
        if spans(&block) {
            return Some(block.start);
        }
        at = Some(block.end);
    }
}

/// Adds `part`, a segment or a block that spans the columns, to the set's
/// box `y` below its top; its first baseline the set's where it is the
/// first part, and its last baseline the set's.
fn place(set: &mut Fragment, part: &Fragment, y: Abs, first: bool) {
    if first {
        set.first_baseline = y + part.first_baseline;
    }
    set.last_baseline = y + part.last_baseline;
    for (pos, item) in part.items.iter() {
        set.push(Point::new(pos.x, pos.y + y), item.clone());
    }
}

/// The set's box as a region's part ends `y` below its top.
fn break_set(set: &mut Fragment, y: Abs) {
    set.size.height = y;
}

/// A segment of a set's columns: the flow, the columns' geometry, and the
/// block that spans the columns below the segment, which ends its columns.
struct Run<'a> {
    flow: &'a ChildFlow,
    geometry: Geometry,
    before: Option<FlowPosition>,
}

/// The columns of a set in one region.
struct Filled {
    /// The set's box, with its columns in it.
    fragment: Fragment,
    /// Where each column that holds content ends, in order: the baseline
    /// of its last line, and its foot, from the set's top.
    feet: Vec<(Abs, Abs)>,
    /// Where in the flow each of those columns starts.
    starts: Vec<Option<FlowPosition>>,
    /// The heights of the columns, added up.
    height_sum: Abs,
    /// What the breaks that end its columns cost, added up, as the core
    /// scores them (widows, orphans, broken keeps, a heading at a column's
    /// foot).
    cost: f64,
    /// The shortest last line of text of its columns, zero where they
    /// report none, and the leading of its paragraph where they tell.
    last_line: Abs,
    last_leading: Option<Abs>,
    /// Where the child flow continues, or `None` where it ends.
    next: Option<FlowPosition>,
    /// Whether the segment ends in the region: the flow ends, or the block
    /// that spans the columns below it comes next.
    ended: bool,
    /// How far down its columns reach without the notes under them.
    text: Abs,
    /// Whether notes under its columns found no room there.
    notes_left: bool,
}

impl Filled {
    /// Whether the region holds the rest of the segment, with its notes.
    fn whole(&self) -> bool {
        self.ended && !self.notes_left
    }

    /// The set's box, with a rule between each two columns that hold
    /// content, as tall as the set, when `rule` gives one.
    fn finish(&self, flow: &ChildFlow, geometry: Geometry, rule: Option<Stroke>) -> Fragment {
        let mut fragment = self.fragment.clone();
        let height = fragment.size.height;
        if let Some(rule) = rule
            && height > Abs::zero()
        {
            for i in 1..self.feet.len() {
                let x = geometry.gap_middle(i);
                let mut path = Path::new();
                path.move_to(Point::new(x, Abs::zero()));
                path.line_to(Point::new(x, height));
                fragment.push(
                    Point::zero(),
                    FragmentItem::shape(Shape::stroked(path, rule.clone()), flow.location.source),
                );
            }
        }
        fragment
    }
}

/// The largest `column-min-lines`: a larger one sets this many.
const MAX_MIN_LINES: i64 = 1000;

/// The most layouts of a set's columns that balancing's search tries in a
/// region, past the one that fills them in order.
const MAX_TRIES: usize = 16;

/// The heights within a line above the shortest that balancing tries
/// where the shortest breaks its columns at a cost.
const EXTRA_CANDIDATES: usize = 4;

/// The columns of a set that ends in its region, balanced (SPEC §13.2):
/// as short as they can be while they still hold the rest of the flow,
/// found by a binary search of at most [`MAX_TRIES`] layouts between the
/// height the material would take spread evenly and the height of `full`,
/// the columns filled in order. With a baseline grid the height is a whole
/// number of grid lines. A line is the distance from one of the set's
/// lines to the next: the shortest last line of a column the core reports
/// with its paragraph's leading, a whole number of grid lines on a grid, or
/// `line.estimate` where the core reports none. Of the layouts tried that
/// hold the rest, those within a line of the shortest are candidates;
/// where the shortest breaks its columns at a cost, up to
/// [`EXTRA_CANDIDATES`] taller heights within a line of it are tried too,
/// and the cheapest by [`score`] wins.
#[allow(clippy::too_many_arguments)]
fn balance(
    cx: &mut dyn LayoutCx,
    run: &Run<'_>,
    at: Option<FlowPosition>,
    grid: Option<(Abs, Abs)>,
    full: Filled,
    line: Line,
    weight: f64,
) -> Filled {
    let geometry = run.geometry;
    let step = grid.map(|(step, _)| step);
    // Heights as whole grid lines from the segment's top, or as whole
    // hundredths of a point.
    let unit = step.unwrap_or(Abs::pt(0.01));
    let offset = grid.map_or(Abs::zero(), |(_, offset)| offset);
    let to_units = |h: Abs| ((h - offset).to_pt() / unit.to_pt()).ceil().max(0.0) as i64;
    let height = |k: i64| offset + unit * k as f64;
    let full_height = full.fragment.size.height;
    let mut high = to_units(full_height);
    // No height below the material spread evenly holds it: the search
    // starts one unit below that, so that the even split itself is tried.
    let mut low = (to_units(full.height_sum / geometry.count as f64) - 1)
        .max(0)
        .min(high);
    let mut candidates = Vec::new();
    // Each layout is checked to the resolution of half a point, or of one
    // grid line.
    let resolution = if step.is_some() { 1 } else { 50 };
    let mut tries = 0;
    let evenly = low;
    // Where the whole region splits a note, so may a height.
    let left = full.notes_left;
    let fits = |filled: &Filled| filled.ended && (left || !filled.notes_left);
    let mut lowered = low == 0;
    candidates.push(full);
    while tries < MAX_TRIES {
        if high - low <= resolution {
            // Material spread evenly takes less than its columns add up to
            // where one reaches the region's foot for a float or notes
            // there: with every height tried tall enough, the search goes on
            // below.
            if lowered || low != evenly {
                break;
            }
            lowered = true;
            tries = 0;
            low = 0;
            continue;
        }
        tries += 1;
        let mid = low + (high - low) / 2;
        match fill(cx, run, at.clone(), height(mid), false) {
            Some(filled) if fits(&filled) => {
                high = to_units(filled.fragment.size.height).min(mid);
                candidates.push(filled);
            }
            _ => low = mid,
        }
    }
    let shortest = candidates
        .iter()
        .map(|c| c.fragment.size.height)
        .fold(Abs::inf(), Abs::min);
    // A line, from the body text's lines: the shortest last line any
    // column reports, so that a tall line (a heading, an inline image)
    // does not stretch it, with the leading the core's heights leave out.
    let reported = candidates
        .iter()
        .filter(|c| c.last_line > Abs::zero())
        .min_by(|a, b| a.last_line.to_pt().total_cmp(&b.last_line.to_pt()));
    let mut line = match reported {
        Some(c) => line.pitch(c.last_line, c.last_leading, None),
        None => line.estimate,
    };
    if let Some(step) = step {
        line = step * (line.to_pt() / step.to_pt()).ceil().max(1.0);
    }
    // Where the shortest breaks its columns at a cost, taller heights
    // within a line of it may break them more cheaply: a few are tried,
    // each a distinct height, grid lines on a grid.
    let cheapest = candidates
        .iter()
        .filter(|c| c.fragment.size.height == shortest)
        .map(|c| c.cost)
        .fold(f64::INFINITY, f64::min);
    if cheapest > 0.0 {
        let base = to_units(shortest);
        let top = to_units((shortest + line).min(full_height));
        let mut tried: Vec<i64> = Vec::new();
        for k in 1..=EXTRA_CANDIDATES as i64 {
            let units = match step {
                Some(_) => base + k,
                None => base + (top - base) * k / EXTRA_CANDIDATES as i64,
            };
            if units <= base || units > top || tried.contains(&units) {
                continue;
            }
            tried.push(units);
            if let Some(filled) = fill(cx, run, at.clone(), height(units), false)
                && fits(&filled)
            {
                candidates.push(filled);
            }
        }
    }
    let mut best: Option<(f64, Filled)> = None;
    for candidate in candidates {
        let excess = candidate.fragment.size.height - shortest;
        if excess > line {
            continue;
        }
        let score = score(&candidate, excess, line, weight);
        // The cheapest, and of equally cheap ones the shortest.
        let better = best.as_ref().is_none_or(|(b, kept)| {
            score < *b
                || (score == *b && candidate.fragment.size.height < kept.fragment.size.height)
        });
        if better {
            best = Some((score, candidate));
        }
    }
    best.expect("the shortest candidate is within a line of itself")
        .1
}

/// The most ways to make a segment a line taller that [`level`] tries.
const MAX_STRETCHES: usize = 16;

/// The columns of a segment from `at`, balanced on a baseline grid of
/// `step` as `filled`, made level where they end a line apart (SPEC §13.2,
/// D-1344-2): the segment laid out again in columns as tall, a line taller
/// by a space between two of its blocks or by a paragraph set a line
/// longer, in the ways the core gives for each column
/// ([`LayoutCx::stretches`]), the widest space first and the lowest of
/// equally wide ones. The first
/// that ends all its columns level, breaking them at no more cost, wins;
/// where none does, `filled` stays as it is, as a line of space that leaves
/// the columns apart gains nothing.
fn level(
    cx: &mut dyn LayoutCx,
    run: &Run<'_>,
    at: Option<FlowPosition>,
    filled: Filled,
    step: Abs,
) -> Filled {
    if filled.feet.len() < 2 || filled.last_line <= Abs::zero() {
        return filled;
    }
    let line = grid_lines(filled.last_line, step);
    let (nearest, furthest) = apart(&filled);
    let one_line = |by: Abs| (by - line).to_pt().abs() <= LEVEL;
    if !one_line(nearest) || (furthest - line).to_pt().abs() >= step.to_pt() / 2.0 {
        return filled;
    }
    let height = filled.fragment.size.height + Abs::pt(LEVEL);
    // Those of the last column first, which stand lowest. Where that column
    // is the longest, more in it ends below the others.
    let feet = &filled.feet;
    let longest = feet.iter().map(|f| f.0).fold(Abs::zero(), Abs::max);
    let mut ways = Vec::new();
    let mut end = filled.next.as_ref();
    for (i, start) in filled.starts.iter().enumerate().rev() {
        if i + 1 < feet.len() || (longest - feet[i].0).to_pt() > LEVEL {
            ways.extend(cx.stretches(run.flow, start.as_ref(), end, run.geometry.column, line));
        }
        end = start.as_ref();
    }
    let wide = |way: &FlowStretch| way.space.map_or(-1.0, Abs::to_pt);
    ways.sort_by(|a, b| wide(b).total_cmp(&wide(a)));
    for way in ways.iter().take(MAX_STRETCHES) {
        let Some(found) = fill_stretched(cx, run, at.clone(), height, false, Some(way)) else {
            continue;
        };
        let (baselines, feet) = apart(&found);
        if found.whole()
            && found.feet.len() == filled.feet.len()
            && found.cost <= filled.cost
            && baselines.to_pt() <= LEVEL
            && feet.to_pt() < step.to_pt() / 2.0
        {
            return found;
        }
    }
    filled
}

/// How far, in points, columns that end level may be apart by the rounding
/// of sums.
const LEVEL: f64 = 1e-3;

/// How far apart the columns of `filled` end: their last baselines, and
/// their feet, which stand elsewhere below them where a column ends in a
/// table or a picture.
fn apart(filled: &Filled) -> (Abs, Abs) {
    let spread = |of: fn(&(Abs, Abs)) -> Abs| {
        let ends = || filled.feet.iter().map(of);
        ends().fold(Abs::zero(), Abs::max) - ends().fold(Abs::inf(), Abs::min)
    };
    (spread(|f| f.0), spread(|f| f.1))
}

/// The cost of a balanced candidate: the cost of its column breaks
/// ([`break_cost`]), in the core's units, where a widow or an orphan costs
/// 150, plus how much taller it is than the shortest that holds the set,
/// in lines, times `balance-weight`: the cost of a line of unevenness.
fn score(candidate: &Filled, excess: Abs, line: Abs, weight: f64) -> f64 {
    let lines = if line > Abs::zero() {
        excess.to_pt() / line.to_pt()
    } else {
        0.0
    };
    weight * lines + break_cost(candidate)
}

/// The cost of a candidate's column breaks: widows, orphans, keeps and a
/// heading at a column's foot, as the core scores the break that ends
/// each column (SPEC §13.2, D-1125-1 = A).
fn break_cost(candidate: &Filled) -> f64 {
    candidate.cost
}

/// Fills the columns of a segment in order, each `height` tall at most,
/// from `at` up to the block that spans the columns below the segment,
/// the first taking at least a line or a block with `force`: `None` when
/// not even the first column takes anything.
fn fill(
    cx: &mut dyn LayoutCx,
    run: &Run<'_>,
    at: Option<FlowPosition>,
    height: Abs,
    force: bool,
) -> Option<Filled> {
    fill_stretched(cx, run, at, height, force, None)
}

/// [`fill`], of the flow stretched by `stretch`.
fn fill_stretched(
    cx: &mut dyn LayoutCx,
    run: &Run<'_>,
    mut at: Option<FlowPosition>,
    height: Abs,
    force: bool,
    stretch: Option<&FlowStretch>,
) -> Option<Filled> {
    let (flow, geometry) = (run.flow, run.geometry);
    let mut fragment =
        Fragment::new(Size::new(geometry.width, Abs::zero())).with_location(flow.location);
    let mut tallest = Abs::zero();
    let mut height_sum = Abs::zero();
    let mut cost = 0.0;
    let mut last_line = Abs::zero();
    let mut last_leading = None;
    let mut text = Abs::zero();
    let mut notes_left = false;
    let mut feet = Vec::new();
    let mut starts = Vec::new();
    let size = Size::new(geometry.column, height);
    for i in 0..geometry.count {
        let (from, before) = (at.as_ref(), run.before.as_ref());
        let must = force && i == 0;
        let piece = match (stretch, before) {
            (Some(stretch), _) => cx.flow_stretched(flow, from, before, stretch, size, must),
            (None, Some(before)) => cx.flow_into_before(flow, from, before, size, must),
            (None, None) => cx.flow_into(flow, from, size, must),
        };
        if piece.empty {
            // A flow with nothing left in it ends here; one whose next
            // line or block does not fit continues in the next region.
            if piece.next.is_none() {
                at = None;
                break;
            }
            if i == 0 {
                return None;
            }
            break;
        }
        if i == 0 {
            fragment.first_baseline = piece.fragment.first_baseline;
        }
        fragment.last_baseline = piece.fragment.last_baseline;
        tallest = tallest.max(piece.fragment.size.height);
        feet.push((piece.fragment.last_baseline, piece.fragment.size.height));
        starts.push(at.clone());
        height_sum += piece.fragment.size.height;
        cost += piece.cost;
        text = text.max(piece.fragment.size.height - piece.notes);
        notes_left |= piece.notes_left;
        if piece.last_line > Abs::zero()
            && (last_line == Abs::zero() || piece.last_line < last_line)
        {
            last_line = piece.last_line;
            last_leading = piece.last_leading;
        }
        fragment.push_fragment(Point::new(geometry.x(i), Abs::zero()), piece.fragment);
        at = piece.next;
        if at.is_none() || at_span(cx, run, at.as_ref()) {
            break;
        }
    }
    let ended = at.is_none() || at_span(cx, run, at.as_ref());
    fragment.size.height = tallest;
    Some(Filled {
        fragment,
        feet,
        starts,
        height_sum,
        cost,
        last_line,
        last_leading,
        next: at,
        ended,
        text,
        notes_left,
    })
}

/// Whether the flow continues at `at` at the start of the block that spans
/// the columns below the segment, rather than inside the segment:
/// positions are opaque, so the core tells (D-1126-1 = B).
fn at_span(cx: &mut dyn LayoutCx, run: &Run<'_>, at: Option<&FlowPosition>) -> bool {
    run.before.is_some() && cx.peek(run.flow, at).is_some_and(|b| b.here && spans(&b))
}

/// The computed length of `property`, with a font-relative length taken
/// at the element's font size.
fn length(cx: &dyn LayoutCx, flow: &ChildFlow, property: &str) -> Option<Abs> {
    match cx.value(flow, property)? {
        Value::Length(length) => Some(length),
        Value::Em(ems) => Some(em(cx, flow, ems)),
        _ => None,
    }
}

/// `ems` at the element's font size.
fn em(cx: &dyn LayoutCx, flow: &ChildFlow, ems: Em) -> Abs {
    ems.at(font_size(cx, flow))
}

/// The height of a line of the set's text: its font size and its
/// leading, or its `line-height`.
fn line_height(cx: &dyn LayoutCx, flow: &ChildFlow) -> Abs {
    set_height(cx, flow)
        .unwrap_or_else(|| font_size(cx, flow) * 1.2 + leading(cx, flow))
        .max(Abs::zero())
}

/// The `line-height` of the set's text, where it has one.
fn set_height(cx: &dyn LayoutCx, flow: &ChildFlow) -> Option<Abs> {
    match cx.value(flow, "line-height")? {
        Value::Length(l) => Some(l),
        Value::Em(e) => Some(em(cx, flow, e)),
        Value::Number(n) => Some(font_size(cx, flow) * n.get()),
        Value::Int(n) => Some(font_size(cx, flow) * n as f64),
        _ => None,
    }
}

/// The set's leading: the space between two of its lines.
fn leading(cx: &dyn LayoutCx, flow: &ChildFlow) -> Abs {
    if let Some(height) = set_height(cx, flow) {
        return (height - font_size(cx, flow) * 1.2).max(Abs::zero());
    }
    match cx.value(flow, "leading") {
        Some(Value::Length(l)) => l.max(Abs::zero()),
        Some(Value::Em(e)) => e.at(font_size(cx, flow)).max(Abs::zero()),
        _ => Abs::zero(),
    }
}

/// What a line of a set's text measures, for balancing: an estimate from
/// its font size, and its leading, which the core's line heights leave
/// out.
#[derive(Debug, Copy, Clone)]
struct Line {
    estimate: Abs,
    leading: Abs,
}

impl Line {
    /// How far below a line `height` tall, from its ascent to its descent,
    /// the next of the same height stands: with its paragraph's `leading`
    /// between them, or the set's where that is not told,
    /// or on a grid of `step`, on the next of its lines that is clear of
    /// it.
    fn pitch(self, height: Abs, leading: Option<Abs>, step: Option<Abs>) -> Abs {
        match step {
            Some(step) => grid_lines(height, step),
            None => height + leading.unwrap_or(self.leading),
        }
    }
}

/// The whole number of lines of a grid of `step`, one at least, that a line
/// `height` tall takes.
fn grid_lines(height: Abs, step: Abs) -> Abs {
    step * (height.to_pt() / step.to_pt() - 1e-9).ceil().max(1.0)
}

/// The element's font size.
fn font_size(cx: &dyn LayoutCx, flow: &ChildFlow) -> Abs {
    match cx.value(flow, "font-size") {
        Some(Value::Length(size)) => size,
        _ => Abs::pt(11.0),
    }
}

/// A rule from its value, as a border is written: a thickness, a style
/// keyword (`solid`, `dashed`, `dotted`, `none`) and a colour, in any
/// order and each optional (`0.4pt solid $rule`), a thickness in ems taken
/// at `font_size`. A thickness alone is solid black; a colour or style
/// alone is a point thick. `None` for no rule.
pub fn stroke(value: &Value, font_size: Abs) -> Option<Stroke> {
    let items: &[Value] = match value {
        Value::Array(items) => items,
        Value::None | Value::Auto => return None,
        single => std::slice::from_ref(single),
    };
    let mut thickness = None;
    let mut color = None;
    let mut style = "solid";
    for item in items {
        let word = match item {
            Value::Keyword(k) => k.as_str(),
            Value::Str(s) => s.as_str(),
            Value::Length(l) => {
                thickness = Some(*l);
                continue;
            }
            Value::Em(ems) => {
                thickness = Some(ems.at(font_size));
                continue;
            }
            Value::Color(c) => {
                color = Some(*c);
                continue;
            }
            Value::None => return None,
            _ => continue,
        };
        match word {
            "none" | "hidden" => return None,
            "dashed" => style = "dashed",
            "dotted" => style = "dotted",
            _ => style = "solid",
        }
    }
    let thickness = thickness.unwrap_or(Abs::pt(1.0));
    if thickness <= Abs::zero() {
        return None;
    }
    let mut stroke = Stroke::solid(color.unwrap_or(Color::BLACK), thickness);
    match style {
        "dashed" => {
            stroke.dash = Some(Dash {
                array: [thickness * 3.0, thickness * 2.0].into_iter().collect(),
                phase: Abs::zero(),
            });
        }
        "dotted" => {
            stroke.cap = LineCap::Round;
            stroke.dash = Some(Dash {
                array: [Abs::zero(), thickness * 2.0].into_iter().collect(),
                phase: Abs::zero(),
            });
        }
        _ => {}
    }
    Some(stroke)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn rules_read_as_borders() {
        let size = Abs::pt(10.0);
        let rule = stroke(
            &Value::Array(EcoVec::from([
                Value::Length(Abs::pt(0.4)),
                keyword("dashed"),
            ])),
            size,
        )
        .unwrap();
        assert_eq!(rule.thickness, Abs::pt(0.4));
        assert!(rule.dash.is_some());
        assert_eq!(stroke(&Value::None, size), None);
        assert_eq!(stroke(&keyword("none"), size), None);
        assert_eq!(stroke(&Value::Length(Abs::zero()), size), None);
        assert_eq!(
            stroke(&Value::Length(Abs::pt(2.0)), size).unwrap(),
            Stroke::solid(Color::BLACK, Abs::pt(2.0))
        );
        assert_eq!(
            stroke(&Value::Em(Em::new(0.1)), size).unwrap().thickness,
            Abs::pt(1.0)
        );
    }

    #[test]
    fn a_rule_is_typed_as_a_border() {
        let ty = rule_type();
        let rgb = Value::Color(Color::BLACK);
        assert!(ty.accepts(&Value::None));
        assert!(ty.accepts(&Value::Length(Abs::pt(0.4))));
        assert!(ty.accepts(&Value::Array(EcoVec::from([
            Value::Length(Abs::pt(0.4)),
            keyword("dotted"),
            rgb,
        ]))));
        assert!(!ty.accepts(&keyword("double")));
        assert!(!ty.accepts(&Value::Int(3)));
        assert!(!ty.accepts(&Value::Array(EcoVec::from([
            Value::Length(Abs::pt(0.4)),
            keyword("solod"),
        ]))));
    }

    #[test]
    fn every_property_starts_at_a_value_of_its_type() {
        for decl in properties() {
            assert!(decl.ty.accepts(&decl.initial), "{}", decl.name);
        }
    }
}
