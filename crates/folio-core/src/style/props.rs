//! The property registry (SPEC §3.2, §5.2, §10.2): every stylesheet
//! property a build knows, with its type, initial value, inheritance and
//! whether it affects layout or only paint, sorted into property groups.
//!
//! The built-in properties come in the groups of SPEC §5.2. Each component
//! in use adds one group for its properties, named after its namespace. The
//! `docx-*` and `pptx-*` properties of the export group are open-ended: the
//! registry of a build holds those its stylesheets name.

use std::fmt::{self, Debug, Formatter};
use std::sync::LazyLock;

use ecow::{EcoString, EcoVec, eco_format};
use folio_component::{
    Abs, Color, Effect, Em, Name, PropertyDecl, PropertyType, QualifiedName, Value,
};

use crate::component::ComponentHost;

/// A property group: the unit computed styles are shared in (SPEC §5.2).
#[derive(Debug, Copy, Clone, Eq, PartialEq, Ord, PartialOrd, Hash)]
pub struct GroupId(pub(crate) u16);

impl GroupId {
    /// `font`, `font-size`, `color`, ...
    pub const TEXT: Self = Self(0);
    /// `leading`, `indent`, `align`, ...
    pub const PARAGRAPH: Self = Self(1);
    /// `space-before`, `padding`, `border`, ...
    pub const BLOCK: Self = Self(2);
    /// `numbering`, `marker`, `ref-format`, ...
    pub const NUMBERING: Self = Self(3);
    /// `display`, `show-only`.
    pub const VISIBILITY: Self = Self(4);
    /// `template`.
    pub const TEMPLATES: Self = Self(5);
    /// `placement`, `side`, `wrap`, ...
    pub const PLACEMENT: Self = Self(6);
    /// `page-size`, `margin-*`, `header`, ...
    pub const PAGE: Self = Self(7);
    /// `stroke`, `fill`, `palette`, ...
    pub const GRAPHICS: Self = Self(8);
    /// `entrance`, `exit`, `transition`, ...
    pub const ANIMATION: Self = Self(9);
    /// `reveal`, `presentation`, `overflow`, ...
    pub const SLIDES: Self = Self(10);
    /// `export-name`, `export-as`, `docx-*`, `pptx-*`.
    pub const EXPORT: Self = Self(11);
    /// `math-font`, `math-display`, `math-weight`, `math-style`, `decimal-marker`.
    pub const MATH: Self = Self(12);
    /// `extend` (SPEC §7.1).
    pub const EXTENT: Self = Self(13);

    /// The number of built-in groups.
    const BUILTIN: u16 = 14;

    /// The index of the group in a computed style.
    pub fn index(self) -> usize {
        self.0 as usize
    }
}

/// A property of the registry.
#[derive(Debug, Copy, Clone, Eq, PartialEq, Ord, PartialOrd, Hash)]
pub struct PropId(pub(crate) u32);

impl PropId {
    /// The index of the property in the registry.
    pub fn index(self) -> usize {
        self.0 as usize
    }
}

/// A property as the registry knows it.
#[derive(Debug, Clone, Eq, PartialEq, Hash)]
pub struct Property {
    /// Its name: unqualified for a built-in property, qualified with its
    /// component's namespace for a component's.
    pub name: QualifiedName,
    /// The type of its values.
    pub ty: PropertyType,
    /// Its value where no rule sets it and it does not inherit one.
    pub initial: Value,
    /// Whether an element without a value takes its parent's (SPEC §5.1).
    pub inherited: bool,
    /// Whether a change moves anything or only repaints (SPEC §10.2).
    pub effect: Effect,
    /// The group it is computed and shared in.
    pub group: GroupId,
    /// Its position within the group.
    pub slot: u16,
}

/// The properties a build knows, and their groups.
#[derive(Clone, Eq, PartialEq, Hash)]
pub struct Properties {
    props: Vec<Property>,
    /// The name of each group, by index: `text`, ..., or a namespace.
    groups: Vec<EcoString>,
    /// The properties of each group, in slot order.
    members: Vec<Vec<PropId>>,
    /// Built-in and office properties by unqualified name, component
    /// properties by qualified name, sorted.
    by_name: Vec<(QualifiedName, PropId)>,
    /// The Office column mappings of the components' layout containers,
    /// in the order the components are hosted (#1558).
    office_columns: Vec<ColumnProps>,
}

/// A layout container's Office column mapping (`folio_component::
/// OfficeColumns`), its properties resolved (SPEC §3.2, §11): what the Word
/// and PowerPoint writers read to set an element's content as columns,
/// whichever component's container it is (#1558).
#[derive(Debug, Clone, Eq, PartialEq, Hash)]
pub struct ColumnProps {
    /// The number of columns.
    pub count: PropId,
    /// The space between columns.
    pub gap: Option<PropId>,
    /// A rule between columns, unless `none`.
    pub rule: Option<PropId>,
    /// `all` spans the columns.
    pub span: Option<PropId>,
    /// The property and its keyword that fill the columns in order.
    pub in_order: Option<(PropId, Name)>,
    /// A property and its keyword the writers cannot express.
    pub unexpressed: Vec<(PropId, Name)>,
}

impl Debug for Properties {
    fn fmt(&self, f: &mut Formatter<'_>) -> fmt::Result {
        f.debug_struct("Properties")
            .field("len", &self.props.len())
            .field("groups", &self.groups)
            .finish()
    }
}

impl Properties {
    /// The built-in properties, the properties of the components in use, and
    /// the `docx-*` and `pptx-*` properties in `office`.
    pub fn new(host: Option<&ComponentHost>, office: impl IntoIterator<Item = Name>) -> Self {
        let mut this = Self {
            props: Vec::new(),
            groups: GROUP_NAMES.iter().map(|&n| n.into()).collect(),
            members: vec![Vec::new(); GroupId::BUILTIN as usize],
            by_name: Vec::new(),
            office_columns: Vec::new(),
        };
        for builtin in BUILTINS.iter() {
            this.push(builtin.clone());
        }
        let mut office: Vec<Name> = office.into_iter().collect();
        office.sort();
        office.dedup();
        // A built-in `docx-*` property is not an open-ended one.
        office.retain(|name| {
            !BUILTINS
                .iter()
                .any(|b| b.name.namespace.is_none() && b.name.name == *name)
        });
        for name in office {
            this.push(Property {
                name: QualifiedName::unqualified(name),
                ty: PropertyType::Any,
                initial: Value::None,
                inherited: false,
                effect: Effect::Paint,
                group: GroupId::EXPORT,
                slot: 0,
            });
        }
        // `content` calls the furniture functions of the components in use
        // (SPEC §3.2), as a stylesheet names them: unqualified.
        let functions: Vec<Name> = host
            .into_iter()
            .flat_map(ComponentHost::components)
            .flat_map(|c| c.declarations.furniture.iter().map(|f| f.name.clone()))
            .collect();
        if !functions.is_empty()
            && let Some(content) = this
                .props
                .iter_mut()
                .find(|p| p.name.namespace.is_none() && p.name.name.as_str() == "content")
        {
            content.ty = content_type(&functions);
        }
        for component in host.into_iter().flat_map(ComponentHost::components) {
            let namespace = component.manifest.namespace();
            if component.declarations.properties.is_empty() {
                continue;
            }
            let group = GroupId(u16::try_from(this.groups.len()).expect("few groups"));
            this.groups.push(namespace.as_str().into());
            this.members.push(Vec::new());
            for decl in &component.declarations.properties {
                let PropertyDecl {
                    name,
                    ty,
                    initial,
                    inherited,
                    effect,
                    ..
                } = decl.clone();
                this.push(Property {
                    name: QualifiedName::qualified(namespace.clone(), name),
                    ty,
                    initial,
                    inherited,
                    effect,
                    group,
                    slot: 0,
                });
            }
        }
        this.by_name.sort_by(|a, b| a.0.cmp(&b.0));
        let mut office_columns = Vec::new();
        for component in host.into_iter().flat_map(ComponentHost::components) {
            let namespace = component.manifest.namespace();
            let find =
                |name: &Name| this.find(&QualifiedName::qualified(namespace.clone(), name.clone()));
            for container in &component.declarations.containers {
                let Some(columns) = &container.office_columns else {
                    continue;
                };
                // The registry checked that each is the component's own.
                let Some(count) = find(&columns.count) else {
                    continue;
                };
                let mapped = ColumnProps {
                    count,
                    gap: columns.gap.as_ref().and_then(find),
                    rule: columns.rule.as_ref().and_then(find),
                    span: columns.span.as_ref().and_then(find),
                    in_order: (columns.in_order.as_ref())
                        .and_then(|(property, keyword)| Some((find(property)?, keyword.clone()))),
                    unexpressed: columns
                        .unexpressed
                        .iter()
                        .filter_map(|(property, keyword)| Some((find(property)?, keyword.clone())))
                        .collect(),
                };
                office_columns.push(mapped);
            }
        }
        this.office_columns = office_columns;
        this
    }

    /// The Office column mappings of the layout containers in use (#1558).
    pub fn office_columns(&self) -> &[ColumnProps] {
        &self.office_columns
    }

    fn push(&mut self, mut prop: Property) {
        let id = PropId(u32::try_from(self.props.len()).expect("few properties"));
        let members = &mut self.members[prop.group.index()];
        prop.slot = u16::try_from(members.len()).expect("few properties per group");
        members.push(id);
        self.by_name.push((prop.name.clone(), id));
        self.props.push(prop);
    }

    /// A property by its id.
    pub fn get(&self, id: PropId) -> &Property {
        &self.props[id.index()]
    }

    /// A property by its name: unqualified for a built-in property,
    /// qualified for a component's. Unqualified names of component
    /// properties resolve through the component host.
    pub fn find(&self, name: &QualifiedName) -> Option<PropId> {
        self.by_name
            .binary_search_by(|(n, _)| n.cmp(name))
            .ok()
            .map(|i| self.by_name[i].1)
    }

    /// A built-in property by its name, through the table every registry
    /// shares (`style::builtin`): the Office writers ask for
    /// properties by name for every block and paragraph, as layout does.
    /// Panics if there is none: for names the code knows.
    pub fn builtin(&self, name: &str) -> PropId {
        super::builtin::builtin(self, name)
    }

    /// The built-in property of a name, searched for in this registry.
    /// Panics if there is none.
    pub(super) fn search_builtin(&self, name: &str) -> PropId {
        // Unqualified names sort first (`None` before `Some`), by their
        // text, so this finds the property without making a `Name` of
        // `name`, whose check that it is an identifier costs more (#409).
        self.by_name
            .binary_search_by(|(n, _)| match n.namespace {
                Some(_) => std::cmp::Ordering::Greater,
                None => n.name.as_str().cmp(name),
            })
            .map(|i| self.by_name[i].1)
            .expect("a built-in property")
    }

    /// Every property, in id order.
    pub fn iter(&self) -> impl Iterator<Item = (PropId, &Property)> {
        self.props
            .iter()
            .enumerate()
            .map(|(i, p)| (PropId(i as u32), p))
    }

    /// The number of groups.
    pub fn group_count(&self) -> usize {
        self.groups.len()
    }

    /// The name of a group: `text`, `block`, or a component's namespace.
    pub fn group_name(&self, group: GroupId) -> &str {
        &self.groups[group.index()]
    }

    /// The properties of a group, in slot order.
    pub fn members(&self, group: GroupId) -> &[PropId] {
        &self.members[group.index()]
    }

    /// Whether a name is a property of the export group that the registry
    /// takes from the stylesheets that name it.
    pub fn is_office(name: &str) -> bool {
        name.strip_prefix("docx-")
            .or_else(|| name.strip_prefix("pptx-"))
            .is_some_and(|rest| !rest.is_empty())
    }
}

/// What a built-in property would do that no stage does yet, when a
/// declaration sets it to `value` (`None` for a render template): the
/// feature, for a warning that the declaration has no effect (SPEC §7.9).
/// Its initial value asks for nothing. Each entry goes with the work that
/// reads the property: text wrap (§7.7). The properties of animation and slides (§10, §11.3) are read
/// by no target yet: they are reported too, once per build and property
/// ([`by_group`]); drawings read those of graphics (§9.2). Export properties are not: they change
/// only Office files, whose writers read them. Nor is `width`: images read
/// it, and the text stage warns of it on the elements that do not
/// ([`crate::text`]).
pub(super) fn not_implemented(property: &Property, value: Option<&Value>) -> Option<&'static str> {
    if property.name.namespace.is_some() {
        return None;
    }
    // A column break moves a layout container's child flow to its next
    // region; in the page's own flow it falls where it would (SPEC §13.2).
    if matches!(
        property.name.name.as_str(),
        "break-before" | "marker-position"
    ) {
        return None;
    }
    if value == Some(&property.initial) {
        return None;
    }
    Some(match property.name.name.as_str() {
        // SPEC §7.7: text wraps around a rectangle until contour wrap, on
        // one side.
        "wrap-shape" => "text that wraps around a figure's outline",
        "wrap-sides" => "text on both sides of a figure",
        _ => return by_group(property),
    })
}

/// The feature of a property of a group no target reads yet: animation
/// or slides. Drawings read the graphics group (SPEC §9.2). Such a property is reported once per build,
/// at its first declaration, since a theme may set it in many rules.
pub(super) fn by_group(property: &Property) -> Option<&'static str> {
    if property.name.namespace.is_some() {
        return None;
    }
    // The Sequence stage reads these, the PowerPoint writer the fitting
    // of slides (SPEC §10.1, §11.3), and the text stage a dynamic
    // element's `fallback`, `reserve` and `overflow` (§10.5).
    if property.group == GroupId::SLIDES
        && matches!(
            property.name.name.as_str(),
            "presentation"
                | "slide-role"
                | "slide-layout"
                | "slide-area"
                | "slide-master"
                | "slide-background"
                | "reveal"
                | "step"
                | "animation"
                | "animation-frames"
                | "slide-overflow"
                | "slide-fit-margin"
                | "fallback"
                | "reserve"
                | "overflow"
                | "live-static"
                | "static-state"
        )
    {
        return None;
    }
    // Effects are stored with the steps they play on, for the targets that
    // play them; PDF shows the states between them (SPEC §10.2, §10.4).
    Some(match property.group {
        GroupId::SLIDES => "slides",
        _ => return None,
    })
}

/// Where a built-in property applies (SPEC §5.2), for the warning that a
/// declaration on what it cannot apply to has no effect (§7.9).
#[derive(Debug, Copy, Clone, Eq, PartialEq)]
pub(super) enum Applies {
    /// Pages only: the page group, set in `page { .. }`.
    Pages,
    /// Elements, not pages.
    Elements,
    /// Blocks: elements, but not those that are always inline. The block
    /// group but `width` and the box properties ([`Self::Boxes`]), and the
    /// extent group (`extend`).
    Blocks,
    /// Blocks, images and drawings: `width` (SPEC §7.2, D-1632-1), which
    /// sizes the box of a block and the picture of an image or drawing.
    Width,
    /// Images alone: `aspect-ratio`, `object-fit` and `object-position`
    /// (#1633).
    ImageFit,
    /// Elements, inline ones too, whose box they draw (SPEC §7.2):
    /// `padding`, the borders, `background` and `box-decoration-break`.
    /// Not a page's header or footer, whose box is not drawn.
    Boxes,
    /// Pages and their headers and footers: `content` (SPEC §7.1).
    Furniture,
    /// The document's pages as a whole, set in the `page` rule that has no
    /// position or name: `sides` and `page-count-multiple`.
    DocumentPages,
    /// Elements and pages: `counter-reset` (`page { counter-reset:
    /// footnote; }`) and `font-size`, the size a page's margins in `em`
    /// are computed at.
    Anywhere,
    /// Not judged: a component's property, an export property, which only
    /// Office writers read, those of animation and slides, which are
    /// reported as not implemented ([`by_group`]), and those of drawings,
    /// which inherit into the drawings inside any element (SPEC §9.2).
    Unjudged,
}

/// Where a property applies.
pub(super) fn applies_to(property: &Property) -> Applies {
    if property.name.namespace.is_some() {
        return Applies::Unjudged;
    }
    match property.group {
        GroupId::PAGE if property.name.name.as_str() == "content" => Applies::Furniture,
        GroupId::PAGE if matches!(property.name.name.as_str(), "sides" | "page-count-multiple") => {
            Applies::DocumentPages
        }
        GroupId::PAGE => Applies::Pages,
        GroupId::GRAPHICS | GroupId::ANIMATION | GroupId::SLIDES | GroupId::EXPORT => {
            Applies::Unjudged
        }
        _ => match property.name.name.as_str() {
            "counter-reset" | "font-size" => Applies::Anywhere,
            "width" => Applies::Width,
            "aspect-ratio" | "object-fit" | "object-position" => Applies::ImageFit,
            // An inline element draws its box too (SPEC §7.2).
            "background"
            | "padding"
            | "padding-start"
            | "padding-end"
            | "border"
            | "border-top"
            | "border-right"
            | "border-bottom"
            | "border-left"
            | "border-color"
            | "border-radius"
            | "box-decoration-break" => Applies::Boxes,
            _ if property.group == GroupId::BLOCK || property.group == GroupId::EXTENT => {
                Applies::Blocks
            }
            _ => Applies::Elements,
        },
    }
}

/// A hint for a name that is not a property but is often meant as one
/// (SPEC §5.1: one meaning per name).
pub(super) fn confusable(name: &str) -> Option<EcoString> {
    Some(match name {
        "columns" => "`columns` sets text columns and comes from the multicol component; \
                      table columns are `column-tracks`"
            .into(),
        "size" => "the font size is `font-size`; the page size is `page-size`".into(),
        "style" | "italic" => "use `font-style: italic`".into(),
        "weight" | "bold" => "use `font-weight: bold` or a number".into(),
        "colour" => "the property is spelt `color`".into(),
        "margin" => "set `margin-top`, `margin-bottom`, `margin-inner` and `margin-outer`".into(),
        "line-height" => "the distance between lines is `leading`".into(),
        "header" | "footer" => eco_format!(
            "a page's {name} is styled as `page {name} {{ content: ..; }}`, which says what \
             it prints"
        ),
        "text-align" => "use `align`".into(),
        "slide-break" => "slides are explicit: write each slide as a `#slide[..]`, and set \
                          `presentation: handout` on `doc` for a document of pages (SPEC §11.3)"
            .into(),
        "text-indent" => "use `indent`".into(),
        _ if name.starts_with("font") => eco_format!(
            "the font properties are `font`, `font-size`, `font-weight` and `font-style`"
        ),
        _ => return None,
    })
}

const GROUP_NAMES: [&str; GroupId::BUILTIN as usize] = [
    "text",
    "paragraph",
    "block",
    "numbering",
    "visibility",
    "templates",
    "placement",
    "page",
    "graphics",
    "animation",
    "slides",
    "export",
    "math",
    "extent",
];

fn n(text: &str) -> Name {
    Name::new(text).expect("built-in names are identifiers")
}

/// The paper sizes `page-size` names.
pub(crate) const PAPER_SIZES: [&str; 5] = ["A3", "A4", "A5", "letter", "legal"];

fn kw(words: &[&str]) -> PropertyType {
    PropertyType::Keyword(words.iter().map(|w| n(w)).collect())
}

/// The type of `content`: `none`, or text and calls of the core's
/// furniture functions and `functions`, alone or in a list.
fn content_type(functions: &[Name]) -> PropertyType {
    let mut names: EcoVec<Name> = EcoVec::from([
        n("page-number"),
        n("page-count"),
        n("first-mark"),
        n("last-mark"),
        // The document's fields and pieces in boxes (D-1331-1).
        n("field"),
        n("piece"),
        // A deck section's number and the deck's count of them (#1638).
        n("section-number"),
        n("section-count"),
        // A word in the language of the text (D-2127-1).
        n(folio_component::WORD_FURNITURE),
        // A graphic primitive (D-2058-1).
        n(folio_component::DRAWING_FURNITURE),
    ]);
    names.extend(functions.iter().cloned());
    let piece = any_of([PropertyType::Str, PropertyType::Call(names)]);
    any_of([PropertyType::None, piece.clone(), list(piece)])
}

fn any_of(types: impl IntoIterator<Item = PropertyType>) -> PropertyType {
    PropertyType::AnyOf(types.into_iter().collect())
}

fn list(item: PropertyType) -> PropertyType {
    PropertyType::List(Box::new(item))
}

/// A built-in property by its name, for the checks that read its type.
/// Panics if there is none: for names the code knows.
pub(super) fn builtin_property(name: &str) -> &'static Property {
    BUILTINS
        .iter()
        .find(|p| p.name.namespace.is_none() && p.name.name.as_str() == name)
        .expect("a built-in property")
}

/// The built-in properties of SPEC §5.2, group by group.
static BUILTINS: LazyLock<Vec<Property>> = LazyLock::new(|| {
    use Effect::{Layout, Paint};
    use PropertyType::{Any, Auto, Bool, Int, Length, Number, Ratio, Str, Template};

    let mut out = Vec::new();
    let mut group = GroupId::TEXT;
    let mut inherited = true;
    let mut add =
        |name: &str, ty: PropertyType, initial: Value, effect: Effect, g: GroupId, i: bool| {
            out.push(Property {
                name: QualifiedName::unqualified(n(name)),
                ty,
                initial,
                inherited: i,
                effect,
                group: g,
                slot: 0,
            });
        };
    let pt = |v: f64| Value::Length(Abs::pt(v));
    let mm = |v: f64| Value::Length(Abs::mm(v));
    let word = |w: &str| Value::Keyword(n(w));

    // Text: inherited.
    let mut prop =
        |name: &str, ty, initial, effect| add(name, ty, initial, effect, group, inherited);
    prop(
        "font",
        list(Str),
        Value::Array(EcoVec::from([
            Value::Str("New Computer Modern".into()),
            Value::Str(crate::fonts::SYMBOL_FONT.into()),
        ])),
        Layout,
    );
    prop("font-size", Length, pt(11.0), Layout);
    prop(
        "font-weight",
        any_of([Int, kw(&["normal", "bold"])]),
        Value::Int(400),
        Layout,
    );
    prop(
        "font-style",
        kw(&["normal", "italic", "oblique"]),
        word("normal"),
        Layout,
    );
    prop("tracking", Length, pt(0.0), Layout);
    // D-1339-1: the case letters are set in, by the text's language; the
    // text stays as written for search, accessibility and editing.
    prop(
        "text-transform",
        kw(&["none", "uppercase", "lowercase"]),
        word("none"),
        Layout,
    );
    // SPEC §5.2: raises text above the baseline, or lowers it where it is
    // negative, and makes its line as much taller: superscripts such as
    // footnote markers.
    prop("baseline-shift", Length, pt(0.0), Layout);
    prop(
        "features",
        any_of([PropertyType::None, list(Str)]),
        Value::None,
        Layout,
    );
    prop("lang", any_of([Auto, Str]), Value::Auto, Layout);
    prop(
        "color",
        PropertyType::Color,
        Value::Color(Color::BLACK),
        Paint,
    );

    // Paragraph: inherited, so a section's paragraphs follow it.
    group = GroupId::PARAGRAPH;
    let mut prop =
        |name: &str, ty, initial, effect| add(name, ty, initial, effect, group, inherited);
    prop("leading", Length, Value::Em(Em::new(0.65)), Layout);
    // SPEC §7.2 (D-2052-1): the distance between baselines, in place of the
    // font's ascent and descent and `leading`; a number is a multiple of the
    // font size and inherits as that.
    prop(
        "line-height",
        any_of([Auto, Number, Length]),
        Value::Auto,
        Layout,
    );
    prop("indent", Length, pt(0.0), Layout);
    prop(
        "align",
        kw(&["start", "center", "end"]),
        word("start"),
        Layout,
    );
    prop("justify", Bool, Value::Bool(true), Layout);
    prop("hyphenate", any_of([Auto, Bool]), Value::Auto, Layout);
    // SPEC §7.2: punctuation and hyphens hang into the margin.
    prop("protrusion", Bool, Value::Bool(false), Layout);
    prop("widows", Int, Value::Int(2), Layout);
    prop("orphans", Int, Value::Int(2), Layout);

    // Box properties from here on: not inherited.
    inherited = false;
    group = GroupId::BLOCK;
    let mut prop =
        |name: &str, ty, initial, effect| add(name, ty, initial, effect, group, inherited);
    // SPEC §7.3: how a block's lines meet the page's baseline grid:
    // `auto` snaps a paragraph's lines and any other leaf as a block,
    // `lines` every baseline, `block` the line after the block, `none`
    // nothing, `rows` a table's rows to whole grid lines, and a ratio
    // (`1/2`, a number, or `50%`) every baseline to that fraction of the
    // grid (D-79-2).
    // Not inherited, so that a block that snaps as a whole leaves the
    // paragraphs inside it their own. With `block`, where the excess goes.
    prop(
        "grid-snap",
        any_of([
            Auto,
            PropertyType::None,
            kw(&["lines", "block", "rows"]),
            Ratio,
            Number,
        ]),
        Value::Auto,
        Layout,
    );
    prop(
        "grid-snap-align",
        kw(&["below", "above", "centre"]),
        word("below"),
        Layout,
    );
    // `auto` is no space, but between two displays in a row, which stand
    // apart as paragraphs do (D-1981-1).
    for side in ["space-before", "space-after"] {
        prop(side, any_of([Auto, Length]), pt(0.0), Layout);
    }
    prop("padding", any_of([Length, list(Length)]), pt(0.0), Layout);
    // The start and end sides by the block's direction (D-733-1, D-733-3):
    // `auto` takes the side from `padding`, and a `padding` declaration
    // that outranks one of these makes it `auto`.
    for side in ["padding-start", "padding-end"] {
        prop(side, any_of([Auto, Length]), Value::Auto, Layout);
    }
    prop("border", Any, Value::None, Layout);
    // `auto` takes `border`'s value; `none` draws no border on the side.
    for side in ["border-top", "border-right", "border-bottom", "border-left"] {
        prop(side, Any, Value::Auto, Layout);
    }
    // D-1641-3: the colour of the borders, over the one each names; `none`
    // draws no line and keeps the room of its thickness, so that a rule on
    // a state brings a border out without laying anything out again.
    prop(
        "border-color",
        any_of([Auto, PropertyType::None, PropertyType::Color]),
        Value::Auto,
        Paint,
    );
    prop(
        "background",
        any_of([PropertyType::None, PropertyType::Color]),
        Value::None,
        Paint,
    );
    // SPEC §7.2 (#1337): a grid that fills the block's border box behind
    // its content, a list of levels as `grid-levels` takes.
    prop("background-grid", Any, Value::None, Layout);
    // SPEC §7.2 (#1630): the radii of the border box's corners, one to
    // four in CSS's order (top-left, top-right, bottom-right,
    // bottom-left), each a length or a ratio of the box's shorter side
    // (D-1630-1). Paint only: the block is laid out as with square
    // corners.
    prop(
        "border-radius",
        any_of([Length, Ratio, list(any_of([Length, Ratio]))]),
        pt(0.0),
        Paint,
    );
    prop("keep-with-next", Bool, Value::Bool(false), Layout);
    prop("keep-together", Bool, Value::Bool(false), Layout);
    // SPEC §7.1 (#1340): in a two-sided document, a page break that parts
    // two spreads avoids the block, and one that falls in it is a warning
    // (D-1340-1).
    prop("keep-on-spread", Bool, Value::Bool(false), Layout);
    // SPEC §7.1 (#2102): what a page break inside the block costs, beside
    // the 1000 of an empty page, added up over nested blocks (D-2102-1).
    prop("break-cost", Number, Value::Int(0), Layout);
    // SPEC §7.1 (#2216): the fewest lines of the block that a page break
    // inside it leaves on either side (D-2216-1).
    prop("break-min-lines", Int, Value::Int(0), Layout);
    prop(
        "break-before",
        any_of([
            Auto,
            kw(&["page", "column", "odd-page", "even-page"]),
            // A page of a named master (SPEC §7.1): `page(landscape)`.
            PropertyType::Call(EcoVec::from([n("page")])),
        ]),
        Value::Auto,
        Layout,
    );
    prop("breakable", Bool, Value::Bool(true), Layout);
    // Whether an element sets a running mark for headers and footers
    // (SPEC §7.8): `auto` for headings and sections alone.
    prop("running-mark", any_of([Auto, Bool]), Value::Auto, Layout);
    prop("trailer", Template, Value::None, Layout);
    // `margin`: the trailer hangs past the end of its line, outside the
    // width the text is set in (D-1343-1). `below`: it is a block of its
    // own after the element's content (D-2054-1).
    prop(
        "trailer-position",
        kw(&["inside", "margin", "below"]),
        word("inside"),
        Layout,
    );
    // SPEC §7.2: an image's or drawing's width, and a block's border box
    // (D-1632-1): `fit-content` as wide as its widest line, up to the
    // width there is, a length, a ratio or a number of that width.
    prop(
        "width",
        any_of([Auto, Length, Ratio, Number, kw(&["fit-content"])]),
        Value::Auto,
        Layout,
    );
    // SPEC §7.2 (D-1646-1): the box a block is as wide as and aligned in:
    // its parent's content, or the body's, whatever insets lie between.
    prop("align-box", kw(&["parent", "body"]), word("parent"), Layout);
    // SPEC §7.2 (#1633): an image's box and how the image fills it. The
    // box's width over its height (`4 / 3`), else the image's own; the
    // image filling the box stretched (`fill`), whole inside it
    // (`contain`) or covering it, cropped by it (`cover`); and where in the
    // box it stands where it does not fill it, along each axis a ratio of
    // the room left (`0%` the start, `100%` the end), a length from the
    // start, or a keyword. Its `border-radius` clips it.
    prop(
        "aspect-ratio",
        any_of([Auto, Number, Ratio]),
        Value::Auto,
        Layout,
    );
    prop(
        "object-fit",
        kw(&["fill", "contain", "cover"]),
        word("fill"),
        Layout,
    );
    prop(
        "object-position",
        any_of([
            Auto,
            Length,
            Ratio,
            kw(&["left", "centre", "right", "top", "bottom"]),
            list(any_of([
                Length,
                Ratio,
                kw(&["left", "centre", "right", "top", "bottom"]),
            ])),
        ]),
        Value::Auto,
        Layout,
    );
    // SPEC §6.3: sized blocks. The height a block's content box has at
    // least, and ruled lines after its content, as answer space has them:
    // `rule-lines` of them `rule-spacing` apart, each a rule of
    // `rule-stroke` at its foot (`auto`: 0.5pt solid black). They stay on
    // one page unless `rule-breakable: true` lets a page break fall between
    // two of them.
    prop("min-height", Length, pt(0.0), Layout);
    // SPEC §7.2 (D-1634-1): where content stands in a box taller than it:
    // a block with a `min-height`, a cell in its row, a slide's body.
    // `auto` is `start`, and on a slide what `doc` says.
    prop(
        "align-content",
        kw(&["auto", "start", "center", "end"]),
        word("auto"),
        Layout,
    );
    prop(
        "rule-lines",
        any_of([PropertyType::None, Int]),
        Value::None,
        Layout,
    );
    prop("rule-spacing", Length, mm(8.0), Layout);
    prop("rule-stroke", Any, Value::Auto, Layout);
    prop("rule-breakable", Bool, Value::Bool(false), Layout);
    // SPEC §6.3: the height of `display: space` without
    // `rule-lines`: a length, or `auto` for the answer's own height, as a
    // discarded layout measures it, times `space-allowance`, the room
    // handwriting takes beyond print. `space-scale` scales the whole space,
    // `rule-lines`, in whole lines, among it (D-1336-1).
    prop("space-height", any_of([Auto, Length]), Value::Auto, Layout);
    for name in ["space-allowance", "space-scale"] {
        prop(
            name,
            any_of([Ratio, Number]),
            Value::Number(1.0.into()),
            Layout,
        );
    }
    // SPEC §6.3, D-340-2: answer space stays whole unless it fits on no
    // page; `space-breakable: true` lets a page break divide it.
    prop("space-breakable", Bool, Value::Bool(false), Layout);
    // SPEC §7.2: an inline element's box broken across lines (#1631):
    // `slice` leaves the sides at a break open, as if the box were cut
    // there; `clone` closes each part with the padding and borders of the
    // box's sides.
    prop(
        "box-decoration-break",
        kw(&["slice", "clone"]),
        word("slice"),
        Layout,
    );

    group = GroupId::NUMBERING;
    let mut prop =
        |name: &str, ty, initial, effect| add(name, ty, initial, effect, group, inherited);
    // One meaning per name (SPEC §5.1): a pattern string such as "1.".
    prop(
        "numbering",
        any_of([PropertyType::None, Str]),
        Value::None,
        Layout,
    );
    // The counters to restart, by name: `figure`, `"exam.question"`. A
    // qualified name is not a keyword, so the Resolve stage checks the
    // names (SPEC §4.5).
    prop("counter-reset", Any, Value::None, Layout);
    // The counters to count within the element, as `counter-reset` names
    // them: they restart at it, and its number comes before theirs.
    prop("counters-within", Any, Value::None, Layout);
    // `auto`: the element's number, or a figure's word and number; `none`;
    // or a string set in its place, such as "•".
    prop(
        "marker",
        any_of([Auto, PropertyType::None, Str]),
        Value::Auto,
        Layout,
    );
    // `inside` sets the marker in the first line; `hanging 8mm` hangs it
    // in a gutter before the text, `hanging` in one of 1.5em.
    prop(
        "marker-position",
        any_of([
            Auto,
            kw(&["inside", "hanging"]),
            list(any_of([kw(&["hanging"]), Length])),
        ]),
        Value::Auto,
        Layout,
    );
    // `auto`: the reference word and the number (`Figure 2.1`); `number`:
    // the number alone.
    prop(
        "ref-format",
        any_of([Auto, kw(&["number"])]),
        Value::Auto,
        Layout,
    );
    // Outlines and figure lists (SPEC §4.5, D-65-2): `drop` leaves out a
    // single full stop that ends an entry's title (a caption's), so the
    // page follows it cleanly; `keep` shows the title as written.
    prop("title-stop", kw(&["drop", "keep"]), word("drop"), Layout);

    group = GroupId::VISIBILITY;
    let mut prop =
        |name: &str, ty, initial, effect| add(name, ty, initial, effect, group, inherited);
    prop(
        "display",
        any_of([
            Auto,
            // `none` is the literal of the expression language.
            PropertyType::None,
            kw(&["block", "inline", "run-in", "hidden", "space", "overlay"]),
            // SPEC §6.3: `placeholder("Solution in the mark scheme")`.
            PropertyType::Call(EcoVec::from([n("placeholder")])),
        ]),
        Value::Auto,
        Layout,
    );
    // SPEC §7.2, D-1643-1: what stands between an element set with
    // `display: run-in` and the paragraph it starts, in the element's
    // style.
    prop(
        "run-in-separator",
        Str,
        Value::Str("\u{2003}".into()),
        Layout,
    );
    prop("show-only", Any, Value::None, Layout);
    // SPEC §6.2, D-1335-1: the collection a shown block moves to, which
    // `#collected` of that name prints.
    prop(
        "collect",
        any_of([PropertyType::None, Str]),
        Value::None,
        Layout,
    );
    // SPEC §6.3, D-1712-1: whether an element, with all it holds, is seen.
    // Its space is the same either way, so a component's state may show or
    // hide it.
    prop(
        "visibility",
        kw(&["visible", "hidden"]),
        word("visible"),
        Paint,
    );

    group = GroupId::TEMPLATES;
    let mut prop =
        |name: &str, ty, initial, effect| add(name, ty, initial, effect, group, inherited);
    prop("template", Any, Value::Auto, Layout);
    // SPEC §5.3: how a block broken across pages draws its template's
    // backdrop: `slice` (not implemented yet: drawn as `clone`, #1212) or
    // `clone`, the whole backdrop fitted to each slice. Paint only: a
    // backdrop changes no size and no break.
    prop(
        "backdrop-break",
        kw(&["slice", "clone"]),
        Value::Keyword(n("slice")),
        Paint,
    );

    // SPEC §7.1: the horizontal span a block is laid out in, the body or
    // the body with the margin column on one side or both. Blocks and
    // containers, such as column sets; not inherited.
    group = GroupId::EXTENT;
    let mut prop =
        |name: &str, ty, initial, effect| add(name, ty, initial, effect, group, inherited);
    prop(
        "extend",
        any_of([PropertyType::None, kw(&["outer", "inner", "both"])]),
        Value::None,
        Layout,
    );

    group = GroupId::PLACEMENT;
    let mut prop =
        |name: &str, ty, initial, effect| add(name, ty, initial, effect, group, inherited);
    prop(
        "placement",
        any_of([
            Auto,
            kw(&["here", "float", "top", "bottom", "page", "wrap", "margin"]),
        ]),
        Value::Auto,
        Layout,
    );
    prop(
        "side",
        any_of([Auto, kw(&["inner", "outer", "left", "right"])]),
        Value::Auto,
        Layout,
    );
    // SPEC §7.5: floats. A float's class keeps source order with the other
    // floats of its class (`auto`: its element's name); `max-defer` is how
    // many pages it may wait after its anchor's page before a page of
    // floats is forced.
    prop("float-order", Any, Value::Auto, Layout);
    prop("max-defer", Int, Value::Int(2), Layout);
    // SPEC §7.5, D-1121-1: where a float inside a layout container goes,
    // the container's float areas (the top or foot of its column) or the
    // page body's.
    prop(
        "float-area",
        kw(&["container", "page"]),
        word("container"),
        Layout,
    );
    // SPEC §7.6: margin notes. How far above its anchor's line a note may
    // move to make room for the next (`auto`: as far as the column's top,
    // D-81-3), and the narrowest margin column it is set in: in a narrower
    // one, or on a page without one, it is an error (D-81-1).
    prop(
        "note-max-raise",
        any_of([Auto, Length]),
        Value::Auto,
        Layout,
    );
    prop("note-min-width", Length, mm(20.0), Layout);
    // SPEC §7.1: the point of a margin note or `wrap` float that is level
    // with the line it stands beside: an edge, the middle, its first
    // baseline or that of a part (`baseline(caption)`). `auto`: the first
    // baseline, or the top of a margin figure that starts with a picture
    // and of a `wrap` float (D-965-1, D-965-2, D-1778-1).
    prop(
        "align-point",
        any_of([
            Auto,
            kw(&["top", "center", "bottom", "baseline"]),
            PropertyType::Call(EcoVec::from([n("baseline")])),
        ]),
        Value::Auto,
        Layout,
    );
    // How far a margin figure anchored at the start of a paragraph reaches
    // into the body (`bleed: body 20mm`), the text beside it wrapping
    // around it (SPEC §7.6, D-82-4).
    prop("bleed", Any, Value::None, Layout);
    // SPEC §7.7: text wrap. A `wrap` float stands against the side `side`
    // gives (`auto`: the outer side) and text takes the free side beside
    // it, the wider unless `wrap-sides: both`, `wrap-gap` from it, where
    // that is at least `wrap-min-line` of the body. Blocks that meet it are
    // set below it unless `wrap-clear: none`. It stands level with the
    // first line of its paragraph, or with `wrap-align: anchor-line` its
    // anchor's line, by the point `align-point` names (D-1778-1).
    prop(
        "wrap-sides",
        any_of([Auto, kw(&["both"])]),
        Value::Auto,
        Layout,
    );
    prop("wrap-gap", Length, pt(6.0), Layout);
    prop(
        "wrap-min-line",
        Ratio,
        Value::Ratio(folio_component::Ratio::new(0.25)),
        Layout,
    );
    prop(
        "wrap-clear",
        any_of([PropertyType::None, kw(&["block"])]),
        word("block"),
        Layout,
    );
    prop(
        "wrap-align",
        any_of([Auto, kw(&["anchor-line"])]),
        Value::Auto,
        Layout,
    );
    prop("wrap-shape", Any, Value::Auto, Layout);
    prop("column-tracks", Any, Value::Auto, Layout);
    // SPEC §7.4: tables. The heights of a grid's rows, as `column-tracks`
    // gives the widths of its columns: lengths are the least height of a
    // row, `auto`, `fr` and the rest grow with its content. A row breaks
    // across pages only with `row-breakable: true` on its grid.
    prop("row-tracks", Any, Value::Auto, Layout);
    prop("row-breakable", Bool, Value::Bool(false), Layout);
    // The rule under a grid's header rows, drawn at the foot of the last
    // of them across the grid's content, wherever they are set again: a
    // border such as `0.5pt solid black`, or `none` (D-62-2).
    prop("header-rule", Any, Value::None, Layout);

    group = GroupId::PAGE;
    let mut prop =
        |name: &str, ty, initial, effect| add(name, ty, initial, effect, group, inherited);
    // A paper size, a paper size turned (`A4 landscape`), or a width and
    // a height (D-77-3); `style::value` refuses the other lists.
    prop(
        "page-size",
        any_of([
            kw(&PAPER_SIZES),
            Length,
            list(any_of([
                kw(&["A3", "A4", "A5", "letter", "legal", "landscape", "portrait"]),
                Length,
            ])),
        ]),
        word("A4"),
        Layout,
    );
    // Two-sided documents mirror their margins on left-hand pages
    // (D-77-1).
    prop("sides", kw(&["one", "two"]), word("one"), Layout);
    // Pads the document with pages of the `blank` master to a multiple of
    // 2 or 4 pages.
    prop("page-count-multiple", Int, Value::Int(1), Layout);
    // How the pages of a master are numbered (SPEC §7.1, D-881-1): each
    // numbering counts its own pages. In a deck the slides' numbers count.
    prop(
        "page-numbering",
        any_of([PropertyType::None, Str]),
        Value::Str("1".into()),
        Layout,
    );
    // How the pages of a master are broken (SPEC §7.1, D-2103-1): by
    // looking at the pages after them, or each alone.
    prop(
        "page-breaks",
        kw(&["look-ahead", "forward"]),
        word("look-ahead"),
        Layout,
    );
    // Graphic primitives drawn on every page of a master behind all it
    // shows (SPEC §7.1, D-1637-1).
    prop("backdrop", Template, Value::None, Paint);
    // SPEC §7.5: what a page gives its floats at the top and foot of its
    // body: at most `float-area-max` of the body's height, leaving the text
    // at least `text-area-min`, and at most `max-floats-top` at the top.
    prop(
        "float-area-max",
        Ratio,
        Value::Ratio(folio_component::Ratio::new(0.7)),
        Layout,
    );
    prop(
        "text-area-min",
        Ratio,
        Value::Ratio(folio_component::Ratio::new(0.2)),
        Layout,
    );
    prop("max-floats-top", Int, Value::Int(2), Layout);
    for side in [
        "margin-top",
        "margin-bottom",
        "margin-inner",
        "margin-outer",
    ] {
        prop(side, Length, mm(20.0), Layout);
    }
    prop("margin-column", Any, Value::None, Layout);
    prop(
        "baseline-grid",
        any_of([PropertyType::None, Length]),
        Value::None,
        Layout,
    );
    // SPEC §7.3: where the grid's lines start, from the body's top.
    prop("grid-offset", Length, Value::Length(Abs::zero()), Layout);
    // SPEC §7.3: the secondary grid of footnotes and margin notes.
    prop(
        "footnote-grid",
        any_of([PropertyType::None, Length]),
        Value::None,
        Layout,
    );
    // What a page's header and footer print, and a `blank` page in its
    // body (D-77-4): text, `page-number()`, `page-count()` (D-1330-1),
    // running marks and the
    // furniture functions of the components in use (SPEC §7.8), which
    // [`Properties::new`] adds.
    prop("content", content_type(&[]), Value::None, Layout);

    // Graphics inherit within a drawing (SPEC §9.2). What changes a
    // drawing's size (widths, heads, symbols, labels) is layout; colours,
    // dashes, fills and hatching only repaint (SPEC §10.2).
    group = GroupId::GRAPHICS;
    let mut prop = |name: &str, ty, initial, effect| add(name, ty, initial, effect, group, true);
    let dash_style = kw(&["solid", "dashed", "dotted"]);
    // `stroke: 1.2pt $ink`: a width, a colour and a dash style, each at
    // most once and in any order, or `none`.
    prop(
        "stroke",
        any_of([
            PropertyType::None,
            Auto,
            Length,
            PropertyType::Color,
            dash_style.clone(),
            list(any_of([Length, PropertyType::Color, dash_style.clone()])),
        ]),
        Value::Auto,
        Layout,
    );
    prop(
        "stroke-color",
        any_of([Auto, PropertyType::Color]),
        Value::Auto,
        Paint,
    );
    prop("stroke-width", any_of([Auto, Length]), Value::Auto, Layout);
    // `none` or `solid` for a solid line, a style, or dash and gap
    // lengths: `dash: 4pt 2pt`.
    prop(
        "dash",
        any_of([PropertyType::None, Auto, dash_style, list(Length), Length]),
        Value::Auto,
        Paint,
    );
    prop(
        "line-cap",
        kw(&["butt", "round", "square"]),
        word("butt"),
        Paint,
    );
    prop(
        "line-join",
        kw(&["miter", "round", "bevel"]),
        word("miter"),
        Paint,
    );
    // `fill: palette` is the primitive's entry of the `palette`.
    prop(
        "fill",
        any_of([
            PropertyType::None,
            Auto,
            kw(&["palette"]),
            PropertyType::Color,
        ]),
        Value::Auto,
        Paint,
    );
    prop(
        "opacity",
        any_of([Ratio, Number]),
        Value::Ratio(folio_component::Ratio::new(1.0)),
        Paint,
    );
    // `hatch: 45deg 3pt`: lines at an angle, a distance apart, across a
    // closed shape (SPEC §9.2); checked where drawings read it.
    prop(
        "hatch",
        any_of([PropertyType::None, Any]),
        Value::None,
        Paint,
    );
    let symbols: Vec<&str> = folio_draw::SymbolKind::NAMES.to_vec();
    // `symbol: cross 3pt`: a kind and, optionally, its size.
    prop(
        "symbol",
        any_of([
            PropertyType::None,
            Auto,
            kw(&symbols),
            list(any_of([kw(&symbols), Length])),
        ]),
        Value::Auto,
        Layout,
    );
    prop("symbol-size", any_of([Auto, Length]), Value::Auto, Layout);
    // `head: stealth 5pt`: a kind and, optionally, its size. `auto` is a
    // stealth head on an arrow and none on any other line.
    let heads: Vec<&str> = folio_draw::HeadKind::NAMES.to_vec();
    let head = any_of([
        PropertyType::None,
        Auto,
        kw(&heads),
        list(any_of([kw(&heads), Length])),
    ]);
    prop("head", head.clone(), Value::Auto, Layout);
    prop("tail", head, Value::None, Layout);
    prop("head-size", any_of([Auto, Length]), Value::Auto, Layout);
    // Labels (SPEC §9.3): where along the line a label stands (`start`,
    // `middle`, `end` or a ratio of its length), on which side of that
    // point, and how far from it.
    prop(
        "label-position",
        any_of([Auto, kw(&["start", "middle", "end"]), Ratio]),
        Value::Auto,
        Layout,
    );
    let sides: Vec<&str> = folio_draw::Side::NAMES.to_vec();
    prop(
        "label-side",
        any_of([Auto, kw(&sides)]),
        Value::Auto,
        Layout,
    );
    prop("label-gap", Length, pt(3.0), Layout);
    // Whether labels and legends keep clear of a primitive's lines, or
    // treat them as paper: `none` (SPEC §9.3, D-1230-1).
    prop(
        "label-avoid",
        any_of([Auto, PropertyType::None]),
        Value::Auto,
        Layout,
    );
    // How far an axis's tick reaches on each side of it (SPEC §9.2): read
    // on its parts `tick` and `minor-tick`, the latter 1pt in the base
    // stylesheet.
    prop("tick-length", Length, pt(2.0), Layout);
    // The levels of graph paper, finest first (SPEC §9.2, #1337): each a
    // spacing and, optionally, a width, a colour and a dash style.
    prop("grid-levels", Any, mm(5.0), Layout);
    // The corner of the drawing a legend stands in (SPEC §9.3): `auto`
    // for the one whose box meets the fewest of the drawing's lines.
    prop(
        "legend-position",
        any_of([
            Auto,
            kw(&["top-left", "top-right", "bottom-left", "bottom-right"]),
        ]),
        Value::Auto,
        Layout,
    );
    // A list of colours that the primitives taking a colour from it get
    // in order (`:nth`, SPEC §9.2).
    prop(
        "palette",
        any_of([
            Auto,
            PropertyType::None,
            PropertyType::Color,
            list(PropertyType::Color),
        ]),
        Value::Auto,
        Paint,
    );

    // Size (SPEC §9.2): a drawing's extent, by scaling its unit, and the
    // ratio of its `y` unit to its `x` unit. Like `width`, they are the
    // drawing's own and do not inherit.
    add(
        "height",
        any_of([Auto, Length]),
        Value::Auto,
        Layout,
        group,
        false,
    );
    add(
        "aspect",
        any_of([Auto, Number]),
        Value::Auto,
        Layout,
        group,
        false,
    );

    // Effects are render transforms, so paint (SPEC §10.2).
    group = GroupId::ANIMATION;
    let mut prop =
        |name: &str, ty, initial, effect| add(name, ty, initial, effect, group, inherited);
    for name in [
        "entrance",
        "exit",
        "emphasis-effect",
        "state-effect",
        "transition",
    ] {
        prop(name, Any, Value::None, Paint);
    }
    prop(
        "duration",
        any_of([Auto, PropertyType::Duration]),
        Value::Auto,
        Paint,
    );

    group = GroupId::SLIDES;
    let mut prop =
        |name: &str, ty, initial, effect| add(name, ty, initial, effect, group, inherited);
    // SPEC §10.1: `reveal: true` shows a list's items one per step.
    prop("reveal", Bool, Value::Bool(false), Layout);
    // SPEC §10.1: `step: next` shows an element from the step after the
    // highest its slide has named so far, its space kept; nothing after it
    // waits (D-103-3, D-103-4).
    prop(
        "step",
        any_of([PropertyType::None, kw(&["next"])]),
        Value::None,
        Layout,
    );
    // SPEC §10.4: `flatten` shows a slide once, at its last step, as a
    // handout does.
    prop(
        "animation",
        any_of([PropertyType::None, kw(&["flatten"])]),
        Value::None,
        Layout,
    );
    // SPEC §10.3 (D-1295-1): sampled frames of an `#animate`, off by
    // default; `n` samples its function at `n` evenly spaced times after
    // `from`, from 2 to 60. The animation's own, so not inherited.
    prop(
        "animation-frames",
        any_of([PropertyType::None, Int]),
        Value::None,
        Layout,
    );
    // SPEC §10.6: how a live region shows on a static target: its
    // samples on pages of their own, `auto` and `samples`; its defaults
    // alone, `default`; or its defaults and samples as small multiples,
    // `grid`.
    prop(
        "live-static",
        any_of([Auto, kw(&["samples", "default", "grid"])]),
        Value::Auto,
        Layout,
    );
    // SPEC §10.5, §10.6: what a rendering larger than its reserved box
    // is: `error`, or accepted by `clip` and `shrink`; `auto`, an error
    // for a live region and a warning for a dynamic element.
    prop(
        "overflow",
        any_of([Auto, kw(&["error", "clip", "shrink"])]),
        Value::Auto,
        Layout,
    );
    // SPEC §10.5: the box a dynamic element or live region occupies,
    // `auto`, a size (a width, a share of the body's, and a height), or a
    // string measured in its font.
    prop(
        "reserve",
        any_of([Auto, Length, Ratio, list(any_of([Length, Ratio])), Str]),
        Value::Auto,
        Layout,
    );
    // SPEC §10.5: what a dynamic element shows on a static target: its
    // component's fallback (`auto`), its caption, nothing, or text.
    prop(
        "fallback",
        any_of([
            Auto,
            PropertyType::None,
            kw(&["caption"]),
            Str,
            PropertyType::Call(EcoVec::from([n("text")])),
        ]),
        Value::Auto,
        Layout,
    );
    // SPEC §10.5 (D-1712-2): the state a dynamic element shows on a static
    // target: the one it starts in (`auto`), or another it declares.
    prop("static-state", Any, Value::Auto, Layout);
    // SPEC §11.3: what an element is on its slide, and the layout of the
    // slide it is on.
    prop(
        "slide-role",
        any_of([Auto, kw(&["title", "picture", "notes"])]),
        Value::Auto,
        Layout,
    );
    prop("slide-layout", any_of([Auto, Str]), Value::Auto, Layout);
    // SPEC §11.3 (D-1640-1): the area of its slide's layout an element at
    // the top of a slide stands in, by its name (`slide_area`).
    prop("slide-area", Any, Value::Auto, Layout);
    // SPEC §11.3 (D-1014-2): the slide's own background, read on the
    // `#slide` element, over its slide master's `background`.
    prop(
        "slide-background",
        any_of([PropertyType::None, PropertyType::Color]),
        Value::None,
        Paint,
    );
    // SPEC §11.3 (D-1014-6, D-1314-1): what a build of a document with
    // slides makes, read on the `doc` element: `auto`, a deck where it has
    // a `#slide` and in PowerPoint and live builds, `deck`, its slides in
    // every target, or `handout`, a document of pages.
    prop(
        "presentation",
        kw(&["auto", "deck", "handout"]),
        word("auto"),
        Layout,
    );
    // How many levels of bullets a slide master's `body` placeholder has,
    // for the Office writer (SPEC §11.3).
    prop("bullet-levels", any_of([Auto, Int]), Value::Auto, Layout);

    // SPEC §11.3 (D-1014-2): the slide master a slide is a page of, by
    // its name: `auto`, the deck's, or a master the stylesheets define.
    // Inherited, so that a rule on `doc` chooses the deck's master and a
    // slide's content knows the master whose placeholders style it.
    add(
        "slide-master",
        any_of([Auto, Str]),
        Value::Auto,
        Layout,
        group,
        true,
    );

    // SPEC §11.3: what PowerPoint does with text too long for a slide's
    // body placeholder, and the share of its height kept free. Inherited,
    // so that the block that starts a slide has the document's unless a
    // rule sets its own.
    add(
        "slide-overflow",
        any_of([Auto, kw(&["shrink", "split", "error"])]),
        Value::Auto,
        Layout,
        group,
        true,
    );
    add(
        "slide-fit-margin",
        Ratio,
        Value::Ratio(folio_component::Ratio::new(0.05)),
        Layout,
        group,
        true,
    );

    // Export properties do not change Folio's own output.
    group = GroupId::EXPORT;
    let mut prop =
        |name: &str, ty, initial, effect| add(name, ty, initial, effect, group, inherited);
    prop(
        "export-name",
        any_of([PropertyType::None, Str]),
        Value::None,
        Paint,
    );
    // SPEC §9.4: drawings, generated graphics and templates' inline
    // drawings go to Office files as pictures, or with `native` as
    // editable shapes, a drawing the shapes writer cannot express as its
    // picture with an export-report entry.
    prop(
        "export-as",
        kw(&["image", "native"]),
        Value::Keyword(n("image")),
        Paint,
    );
    // SPEC §11.2, D-111-1: the Word template (`.dotx`) a DOCX build is
    // written on, read on `doc`: a path relative to the stylesheet, which
    // the style stage resolves to a path in the project.
    prop(
        "docx-template",
        any_of([PropertyType::None, Str]),
        Value::None,
        Paint,
    );
    // SPEC §11.2, D-110-1: what a note (a footnote, sidenote or margin
    // figure) becomes in Word: a text box in the margin beside its
    // anchor, or a Word footnote. The base stylesheet makes footnotes
    // footnotes; classes let a document have both.
    prop(
        "docx-note",
        kw(&["text-box", "footnote"]),
        Value::Keyword(n("text-box")),
        Paint,
    );

    // SPEC §11.3, #1639: what a grid becomes in PowerPoint: a table, a
    // shape for each cell where layout sets it, or as its cells need.
    prop(
        "pptx-grid",
        any_of([Auto, kw(&["table", "shapes"])]),
        Value::Auto,
        Paint,
    );

    // Math (SPEC §8.1): inherited, like text properties, so that a
    // section or the whole document can set them.
    group = GroupId::MATH;
    let mut prop = |name: &str, ty, initial, effect| add(name, ty, initial, effect, group, true);
    // The families formulas are set in (SPEC §8.2), the first available
    // first; New Computer Modern Math, which is bundled, by default.
    prop(
        "math-font",
        list(Str),
        Value::Array(EcoVec::from([Value::Str(
            "New Computer Modern Math".into(),
        )])),
        Layout,
    );
    // The style inline formulas are set in (SPEC §8.2, D-1333-1): `inline`
    // is TeX's text style, `display` that of displays, whose fractions keep
    // the size of the text.
    prop(
        "math-display",
        kw(&["inline", "display"]),
        Value::Keyword(n("inline")),
        Layout,
    );
    // The weight formulas are set in (SPEC §8.2, D-2056-1): `auto` is that
    // of the text around them; `regular` leaves formulas in bold text
    // light, but for a quantity alone, which is text.
    prop(
        "math-weight",
        any_of([Auto, kw(&["regular", "bold"])]),
        Value::Auto,
        Layout,
    );
    // How a vector is set: `math.vector { math-style: bold-upright; }`.
    // `auto` is bold upright; `arrow` an italic letter under an arrow. A
    // unit vector takes its vector's style with a hat in place of the
    // arrow.
    prop(
        "math-style",
        any_of([Auto, kw(&["bold-upright", "bold-italic", "arrow"])]),
        Value::Auto,
        Layout,
    );
    // The decimal marker of quantities and numbers: `auto` follows the
    // language of the text (a point in English, a comma in Polish).
    prop(
        "decimal-marker",
        any_of([Auto, kw(&["point", "comma"])]),
        Value::Auto,
        Layout,
    );

    for p in &out {
        debug_assert!(p.ty.accepts(&p.initial), "initial value of `{}`", p.name);
    }
    out
});

/// How a stylesheet writes the words content gives as strings (SPEC §5.4:
/// content writes a keyword as a string, a stylesheet bare), as each
/// property's type and the checks of its readers decide: what `folio
/// promote` writes when it moves a value out of content.
impl Property {
    /// Whether a stylesheet accepts the word bare, as a keyword, as this
    /// property's value or as an item of it: `bold` for `font-weight`,
    /// `solid` for `border`.
    pub fn accepts_keyword(&self, word: &str) -> bool {
        Name::new(word).is_some_and(|word| {
            super::value::check_property(&super::Declared::Keyword(word), self, false).is_ok()
        })
    }

    /// Whether a stylesheet accepts the text as a string, quoted, as this
    /// property's value or as an item of it: `"Source Serif 4"` for `font`,
    /// but not `"bold"` for `font-weight`, which takes a keyword.
    pub fn accepts_string(&self, text: &str) -> bool {
        let value = super::Declared::Value(crate::eval::Value::Str(text.into()));
        super::value::check_property(&value, self, false).is_ok()
    }

    /// Whether a word content gives as a string is written bare in a
    /// stylesheet: the stylesheet takes it as a keyword and not as a
    /// string, as content's string becomes a keyword there
    /// ([`super::coerce`]).
    pub fn keyword_form(&self, word: &str) -> bool {
        !self.accepts_string(word) && self.accepts_keyword(word)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn builtins_are_unique_and_grouped() {
        let props = Properties::new(None, [n("docx-style"), n("docx-style")]);
        let names: std::collections::HashSet<String> =
            props.iter().map(|(_, p)| p.name.to_string()).collect();
        assert_eq!(names.len(), props.iter().count(), "names are unique");
        let size = props.get(props.builtin("font-size"));
        assert!(size.inherited);
        assert_eq!(size.group, GroupId::TEXT);
        let color = props.get(props.builtin("color"));
        assert_eq!(color.effect, Effect::Paint);
        let space = props.get(props.builtin("space-before"));
        assert!(!space.inherited);
        assert_eq!(space.effect, Effect::Layout);
        let docx = props.get(props.builtin("docx-style"));
        assert_eq!(docx.group, GroupId::EXPORT);
        for (_, p) in props.iter() {
            assert!(p.ty.accepts(&p.initial), "{}", p.name);
            assert_eq!(
                props.members(p.group)[p.slot as usize],
                props.find(&p.name).unwrap()
            );
        }
        assert!(Properties::is_office("pptx-placeholder"));
        assert!(!Properties::is_office("docx-"));
        assert!(confusable("columns").unwrap().contains("column-tracks"));
    }

    #[test]
    fn keyword_forms_follow_the_types_and_their_checks() {
        let props = Properties::new(None, std::iter::empty());
        let get = |name: &str| props.get(props.builtin(name));
        assert!(get("font-weight").keyword_form("bold"));
        assert!(!get("font-weight").keyword_form("heavy"));
        assert!(get("font-style").keyword_form("italic"));
        assert!(get("align").keyword_form("center"));
        assert!(get("placement").keyword_form("wrap"));
        assert!(get("break-before").keyword_form("odd-page"));
        assert!(get("page-size").keyword_form("A5"));
        assert!(get("marker-position").keyword_form("hanging"));
        // Composites: a border's style.
        for border in ["border", "border-top", "header-rule"] {
            assert!(get(border).keyword_form("solid"), "{border}");
            assert!(get(border).keyword_form("dashed"), "{border}");
            assert!(!get(border).keyword_form("wavy"), "{border}");
        }
        // Strings stay strings.
        assert!(!get("font").keyword_form("Arial"));
        assert!(!get("numbering").keyword_form("a"));
        assert!(!get("marker").keyword_form("auto"));
        assert!(get("font").accepts_string("Arial"));
    }
}
