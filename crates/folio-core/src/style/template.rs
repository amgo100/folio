//! Render templates (SPEC §5.3): compiling `render` blocks, choosing an
//! element's template, and expanding it in the Style stage.
//!
//! A template is compiled once per build, with the cascade: its parts
//! (`header`, `body`) become trees of the closed primitive set ([`Item`]),
//! whose literal values (lengths, strings, tokens) are evaluated by the
//! stylesheet evaluator and whose conditions read the element's fields
//! through the operators of the expression language. The primitives are
//! checked against the element's schema, so `slot(answer)` on an element
//! without that slot is an error at the `render` block, in every build.
//!
//! Expanding a template for an element gives an [`Expansion`]: the pieces
//! the text stage collects, each with the computed style of the node it
//! stands for. The nodes a template makes are matched like the parts of
//! the element: its header as the part `header`, `strong` and `emph` as
//! those elements, and `badge`, `row`, `stack`, `box` and `rule` as parts
//! of those names, so `example > header { .. }` and `example badge { .. }`
//! style them. A `grid` and its cells are matched as `grid` and `cell`, so
//! a template's grid looks like a table, and graphic primitives as the
//! elements they are in content, with their classes (`example shape.dot`). Expansions are memoised per
//! build by template, element context, style and the values of the fields
//! the template reads.
//!
//! The display modes apply to the nodes a template makes as they do to
//! elements (SPEC §6.3, D-880-1): expansion leaves out what `display: none`
//! hides and puts a placeholder's text in place of what a node holds, and
//! marks each block that `hidden` or `space` keeps ([`NodeSpace`]), whose
//! content the Select stage then takes out of the trees
//! ([`Expansion::emptied`]).

use std::sync::Arc;

use ecow::{EcoString, EcoVec, eco_format};
use folio_component::{BODY, Body, ElementKind, ElementSchema, FieldType, Name, QualifiedName};
use folio_syntax::Span;
use folio_syntax::ast::{self, AstNode};

use super::computed::ComputedStyle;
use super::props::Properties;
use super::rules::{Decl, DeclValue, Origin};
use super::selector::{CellPlace, NodeName};
use super::value::{Declared, Values};
use crate::diag::{self, Diagnostic};
use crate::eval::{self, Element, ops};
use crate::variants::select::SpaceKind;

/// The names of the primitives of templates (SPEC §5.3), as messages list
/// them.
const PRIMITIVES: &str = "`row`, `stack`, `grid`, `box`, `rule`, `slot`, `field`, `counter`, \
                          `term`, `word`, `text`, `strong`, `emph`, `badge`, `image`, `space` \
                          and `align-start`, `align-center`, `align-end`";

/// The graphic primitives of SPEC §9.1, which templates may use. A
/// template draws all but `label`, which it leaves out with a warning.
const GRAPHICS: &[&str] = &folio_component::GRAPHIC_FURNITURE;

/// Whether `name` is a graphic primitive's (SPEC §5.3, §9.1).
pub(super) fn is_graphic(name: &str) -> bool {
    GRAPHICS.contains(&name)
}

/// The graphic primitives of a declaration of page furniture's `content`
/// compiled (D-2058-1), by their places in it, as its value counts them;
/// `None` for one in error.
#[derive(Debug, Clone, Default)]
pub(super) struct FurnitureGraphics(Vec<Option<Item>>);

/// Compiles the graphic primitives of `declaration`, a `content` of page
/// furniture, in the order its value counts them
/// ([`Values::content`](super::value::Values::content)). What is in error
/// is reported and left out.
pub(super) fn furniture_drawings(
    compile: &Compile<'_>,
    declaration: &folio_syntax::SyntaxNode,
) -> FurnitureGraphics {
    fn visit(node: &folio_syntax::SyntaxNode, compile: &Compile<'_>, out: &mut FurnitureGraphics) {
        if let Some(call) = node.cast::<ast::FuncCall<'_>>()
            && matches!(call.callee(), ast::Expr::Ident(name) if is_graphic(name.get()))
        {
            let mut items = EcoVec::new();
            compile.call(call, &mut items);
            out.0.push(items.into_iter().next());
            return;
        }
        for child in node.children() {
            visit(child, compile, out);
        }
    }
    let mut out = FurnitureGraphics::default();
    visit(declaration, compile, &mut out);
    out
}

/// The drawings that the primitives `places` of `graphics`, written one
/// after another, make in page furniture whose text has the style `style`
/// and whose context is `cx` (D-2058-1): one for those next to each other
/// with one unit, as a template's (D-887-2). `element` is the document.
pub(super) fn furniture_expanded<R: Restyle>(
    restyle: &mut R,
    graphics: &FurnitureGraphics,
    places: &[usize],
    element: &Element,
    style: &ComputedStyle,
    cx: R::Cx,
) -> EcoVec<Drawing> {
    let fields = Fields {
        element,
        hidden: Vec::new(),
        spaces: Vec::new(),
        computed: Default::default(),
    };
    let native = matches!(
        style.value(restyle.props(), restyle.props().builtin("export-as")),
        Some(folio_component::Value::Keyword(k)) if k.as_str() == "native"
    );
    let mut ex = Expander::new(restyle, &fields, true, native);
    let at = At {
        cx,
        block: style.clone(),
        inline: style.clone(),
    };
    let mut out = EcoVec::new();
    for item in places.iter().filter_map(|&n| graphics.0.get(n)?.as_ref()) {
        ex.item(item, &at, &mut out);
    }
    out.into_iter()
        .filter_map(|piece| match piece {
            Piece::Drawing(drawing) => Some(drawing),
            _ => None,
        })
        .collect()
}

/// The names of the parts a template's primitives make, which selectors
/// can name like the parts of an element (see the module docs).
pub(super) const TEMPLATE_PARTS: &[&str] =
    &["header", "badge", "row", "stack", "box", "rule", "backdrop"];

/// The part of a template that decorates its element's block (SPEC §5.3):
/// graphic primitives drawn in its border box, behind its content.
pub const BACKDROP_PART: &str = "backdrop";

/// The name of the part of an element that a template's header is.
pub const HEADER_PART: &str = "header";

/// The name of the part that holds what an element's `trailer` sets (SPEC
/// §5.1, D-2054-1).
pub const TRAILER_PART: &str = "trailer";

/// How a template exports to Office (SPEC §5.3): which row of the table
/// there it falls in, by the most demanding primitive it uses.
#[derive(Debug, Copy, Clone, Eq, PartialEq, Ord, PartialOrd, Hash)]
pub enum OfficeClass {
    /// Block properties only: a paragraph style named by `export-name`, or
    /// in PowerPoint the master's text styles or a formatted shape.
    Block,
    /// A header row above the body: a one-cell table with a named table
    /// style, or grouped shapes.
    HeaderBody,
    /// A `grid` with several cells: a table with a named table style.
    Grid,
    /// Graphic primitives: a picture, or editable shapes with
    /// `export-as: native`.
    Graphic,
}

/// A compiled render template.
#[derive(Debug, Clone, Eq, PartialEq, Hash)]
pub struct Template {
    /// The element it renders.
    pub element: QualifiedName,
    /// Its name, or `None` for the element's default template.
    pub name: Option<Name>,
    /// Where it comes from and its place in source order: of two templates
    /// for one element with one name, the later origin, then the later
    /// one, wins.
    pub priority: (Origin, u32),
    /// The `render` block.
    pub span: Span,
    /// How it exports to Office.
    pub office: OfficeClass,
    /// How it exports with its graphic primitives as editable shapes
    /// (`export-as: native`, SPEC §5.3, §9.4): the class of the rest of it,
    /// its text staying text.
    pub office_native: OfficeClass,
    header: Option<EcoVec<Item>>,
    body: Option<EcoVec<Item>>,
    /// Its backdrop: primitives drawn in the element's border box.
    backdrop: Option<EcoVec<BoxItem>>,
    /// The fields it reads, which its expansion depends on.
    reads: EcoVec<Name>,
}

/// An item of a template's backdrop (SPEC §5.3): a primitive, or primitives
/// shown under a condition.
#[derive(Debug, Clone, Eq, PartialEq, Hash)]
enum BoxItem {
    Graphic(Box<BoxGraphic>),
    If(Cond, EcoVec<BoxItem>, EcoVec<BoxItem>),
}

/// A primitive of a backdrop, its geometry in the element's border box, or
/// of a page master's `backdrop`, its geometry on the page (SPEC §7.1).
#[derive(Debug, Clone, Eq, PartialEq, Hash)]
pub(super) struct BoxGraphic {
    pub(super) name: Name,
    pub(super) geometry: BoxGeometry<eval::Length>,
    pub(super) classes: EcoVec<EcoString>,
    pub(super) children: EcoVec<BoxGraphic>,
    pub(super) span: Span,
    /// What only a page's backdrop gives a primitive.
    pub(super) on_page: super::page_backdrop::OnPage,
}

/// What a graphic primitive placed in a box is part of.
#[derive(Debug, Copy, Clone, Eq, PartialEq)]
pub(super) enum BoxOf {
    /// A render template's `backdrop` (SPEC §5.3).
    Backdrop,
    /// A page master's `backdrop` (SPEC §7.1).
    Page,
}

impl BoxOf {
    /// It, for a message.
    pub(super) fn name(self) -> &'static str {
        match self {
            Self::Backdrop => "backdrop",
            Self::Page => "page backdrop",
        }
    }
}

/// A coordinate or radius of a backdrop (SPEC §5.3): a ratio of the box's
/// width, height or shorter side, and a length added to it (`100% - 6pt`).
#[derive(Debug, Copy, Clone, Default, Eq, PartialEq, Hash)]
pub struct BoxLen<L> {
    /// The ratio of the box's side.
    pub ratio: folio_component::Scalar,
    /// The length added.
    pub length: L,
}

/// A point of a backdrop: across from the box's left edge, up from its foot.
pub type BoxPoint<L> = (BoxLen<L>, BoxLen<L>);

/// The geometry of a backdrop's primitive (SPEC §5.3, §9.1).
#[derive(Debug, Clone, Eq, PartialEq, Hash)]
pub enum BoxGeometry<L> {
    /// A rectangle by two opposite corners.
    Rect(BoxPoint<L>, BoxPoint<L>),
    /// A rectangle with rounded corners, by two opposite corners and the
    /// radius of all four, a ratio of the box's shorter side: in the backdrop
    /// of a page master alone (SPEC §7.1).
    RoundedRect(BoxPoint<L>, BoxPoint<L>, BoxLen<L>),
    /// A circle: its centre and radius, a ratio of the box's shorter side.
    Circle(BoxPoint<L>, BoxLen<L>),
    /// An ellipse: its centre and radii, ratios of the width and height.
    Ellipse(BoxPoint<L>, BoxLen<L>, BoxLen<L>),
    /// A closed polygon.
    Polygon(EcoVec<BoxPoint<L>>),
    /// An open line of a shape.
    Polyline(EcoVec<BoxPoint<L>>),
    /// A line through points (`path`).
    Path {
        /// The points.
        points: EcoVec<BoxPoint<L>>,
        /// Whether it returns to its first point.
        closed: bool,
        /// Whether it is smooth.
        smooth: bool,
    },
    /// An arrow through points.
    Arrow(EcoVec<BoxPoint<L>>),
    /// The middle of a label's box: in the backdrop of a page master alone.
    Label(BoxPoint<L>),
    /// The grid that fills a block's box (`background-grid`, SPEC §7.2),
    /// which no template writes.
    Grid,
    /// A group, which holds the primitives after it.
    Group,
}

impl Template {
    /// Whether it has a header part.
    pub fn has_header(&self) -> bool {
        self.header.is_some()
    }

    /// Whether it has a body part. A template without one shows the
    /// element's content as the element would without a template.
    pub fn has_body(&self) -> bool {
        self.body.is_some()
    }

    /// The fields its items and conditions read: the computed fields among
    /// them are the ones worth computing (D-477-1).
    pub(super) fn reads(&self) -> &[Name] {
        &self.reads
    }
}

/// A primitive of a template, compiled.
#[derive(Debug, Clone, Eq, PartialEq, Hash)]
enum Item {
    /// Text: a string, or `text(..)`.
    Text(EcoString),
    /// A field's value, or the content of a content field, inline.
    Field(Name),
    /// The element's number.
    Counter,
    /// The element's reference word.
    Term,
    /// A word by its key (`word(total-for)`), in the language of the text:
    /// the element's component's, else the core's (SPEC §4.5, §5.3).
    Word(Name, Span),
    /// The content of the body (`slot()`), a slot or a content field, as
    /// blocks; with an element, only the instances of that element in it
    /// (`slot(body, markscheme-note)`, D-478-1).
    Slot(Name, Option<QualifiedName>),
    /// `strong`, `emph` or `badge`: inline items in a style.
    Inline(Inline, EcoVec<Item>),
    /// `row`, `stack` or `grid`: blocks of items. A grid's `columns`
    /// argument declares its `column-tracks`, as a stylesheet writes them;
    /// its cells flow across the tracks of the computed value.
    Layout(Layout, EcoVec<EcoVec<Item>>, Option<Declared>, Span),
    /// `box(..)`: a block.
    Box(EcoVec<Item>),
    /// `align-start`, `align-center` or `align-end`.
    Align(&'static str, EcoVec<Item>, Span),
    /// `rule(..)`: a rule, with the border it draws if one is given.
    Rule(Option<Declared>, Span),
    /// `space(..)`: a space of a length.
    Space(Declared, Span),
    /// `image(path)`: an image of the project, with its width and its
    /// description if given.
    Image(EcoString, Option<Declared>, Option<EcoString>, Span),
    /// A graphic primitive of SPEC §9.1.
    Graphic(Box<Graphic>),
    /// Items shown if a condition holds, else others.
    If(Cond, EcoVec<Item>, EcoVec<Item>),
}

/// A graphic primitive of a template (SPEC §5.3, §9.1), compiled: its
/// fields as content's call would give them, checked against its schema,
/// its classes, the unit it asks its drawing for, and the primitives a
/// group holds.
#[derive(Debug, Clone, Eq, PartialEq, Hash)]
struct Graphic {
    name: Name,
    fields: eval::Dict,
    classes: EcoVec<EcoString>,
    unit: Option<eval::Length>,
    children: EcoVec<Graphic>,
    /// Its label's text (`label:`), or a `label` primitive's body.
    label: Option<LabelSource>,
    span: Span,
}

/// The text of a template drawing's label (SPEC §5.3, §9.3): text in
/// quotes, the value of one of the element's fields (`field(title)`), or
/// its number or marker (`counter()`, `marker()`, D-1644-1).
#[derive(Debug, Clone, Eq, PartialEq, Hash)]
pub enum LabelSource {
    /// Text in quotes.
    Text(EcoString),
    /// The value of a field of the element: a content field's content, or
    /// a plain value's text.
    Field(Name),
    /// The element's number, as `counter()` shows it.
    Number,
    /// The element's marker, as numbering sets it (`1.`, `(a)`).
    Marker,
}

/// A template drawing's label as the Style stage gives it (SPEC §5.3):
/// its text, or the element's number or marker, which Resolve gives after
/// styling and the text stage sets (D-1644-1).
#[derive(Debug, Clone, Eq, PartialEq, Hash)]
pub enum LabelText {
    /// Its text.
    Text(EcoString),
    /// The element's number, as `counter()` shows it.
    Number,
    /// The element's marker.
    Marker,
}

/// An inline primitive.
#[derive(Debug, Copy, Clone, Eq, PartialEq, Hash)]
enum Inline {
    Strong,
    Emph,
    Badge,
}

/// A layout primitive.
#[derive(Debug, Copy, Clone, Eq, PartialEq, Hash)]
enum Layout {
    Row,
    Stack,
    Grid,
}

/// A condition of a template, read per element.
#[derive(Debug, Clone, Eq, PartialEq, Hash)]
enum Cond {
    /// A value.
    Value(eval::Value),
    /// A field's value; `none` where it is not set.
    Field(Name),
    /// `not`.
    Not(Box<Cond>),
    /// A binary operator.
    Binary(ast::BinOp, Box<Cond>, Box<Cond>),
}

impl Cond {
    /// The condition's value for an element.
    fn eval(&self, element: &Fields<'_>) -> eval::Value {
        use ast::BinOp::*;
        match self {
            Self::Value(value) => value.clone(),
            Self::Field(name) => element
                .condition(name)
                .cloned()
                .unwrap_or(eval::Value::None),
            Self::Not(inner) => eval::Value::Bool(!truthy(&inner.eval(element))),
            Self::Binary(op, lhs, rhs) => {
                let bool = eval::Value::Bool;
                match op {
                    And => bool(truthy(&lhs.eval(element)) && truthy(&rhs.eval(element))),
                    Or => bool(truthy(&lhs.eval(element)) || truthy(&rhs.eval(element))),
                    Eq => bool(ops::equal(&lhs.eval(element), &rhs.eval(element))),
                    Neq => bool(!ops::equal(&lhs.eval(element), &rhs.eval(element))),
                    _ => {
                        let ord = ops::compare(&lhs.eval(element), &rhs.eval(element));
                        bool(ord.is_ok_and(|ord| match op {
                            Lt => ord.is_lt(),
                            Leq => ord.is_le(),
                            Gt => ord.is_gt(),
                            _ => ord.is_ge(),
                        }))
                    }
                }
            }
        }
    }

    /// The fields it reads.
    fn reads(&self, out: &mut EcoVec<Name>) {
        match self {
            Self::Value(_) => {}
            Self::Field(name) => {
                if !out.contains(name) {
                    out.push(name.clone());
                }
            }
            Self::Not(inner) => inner.reads(out),
            Self::Binary(_, lhs, rhs) => {
                lhs.reads(out);
                rhs.reads(out);
            }
        }
    }
}

/// The fields of an element as a template reads them. A part that the
/// build's variant removes (`display: none`, left out by the element's
/// `show-only`, or shown as `hidden` or `space` where the element
/// keeps no block for it) is unset. A part shown as `hidden` or
/// `space` that keeps its block is placed by `slot` and `field`, so
/// that its space stands where the template puts it, but conditions read
/// it as unset, so that a template shows nothing of what a variant hides
/// (SPEC §6.3, §6.4).
pub(super) struct Fields<'e> {
    /// The element.
    pub(super) element: &'e Element,
    /// The parts the variant removes.
    pub(super) hidden: Vec<Name>,
    /// The parts the variant shows as a space, with their blocks kept.
    pub(super) spaces: Vec<Name>,
    /// The fields the element's component computes, with their values
    /// (SPEC §3.2, D-477-1): read as the fields it was written with are.
    pub(super) computed: Vec<(Name, eval::Value)>,
}

impl Fields<'_> {
    /// A field's value as `slot` and `field` place it, if it is set and
    /// not removed.
    fn get(&self, name: &Name) -> Option<&eval::Value> {
        if self.hidden.contains(name) {
            return None;
        }
        self.element.field(name.as_str()).or_else(|| {
            self.computed
                .iter()
                .find(|(n, _)| n == name)
                .map(|(_, value)| value)
        })
    }

    /// A field's value as a condition reads it: unset where the variant
    /// removes it or shows it as a space.
    fn condition(&self, name: &Name) -> Option<&eval::Value> {
        if self.spaces.contains(name) {
            return None;
        }
        self.get(name)
    }
}

/// Whether a value holds as a condition: it is set and not `none`,
/// `false`, empty text, empty content or an empty collection.
fn truthy(value: &eval::Value) -> bool {
    match value {
        eval::Value::None => false,
        eval::Value::Bool(b) => *b,
        eval::Value::Str(s) => !s.is_empty(),
        eval::Value::Content(c) => !c.is_empty(),
        eval::Value::Array(a) => !a.is_empty(),
        eval::Value::Dict(d) => !d.is_empty(),
        _ => true,
    }
}

/// What compiling templates needs from the cascade's compiler.
pub(super) struct Compile<'a> {
    pub(super) db: &'a dyn crate::db::Db,
    pub(super) values: &'a Values<'a>,
    /// The element's schema, which slots and fields are checked against.
    pub(super) schema: Option<&'a ElementSchema>,
    /// Whether the template applies to the build: the warning that it
    /// leaves a `label` out is given only then.
    pub(super) applies: bool,
}

impl Compile<'_> {
    /// Compiles a `render` block for an element. `None` after an error that
    /// leaves nothing to render, which is reported.
    pub(super) fn template(
        &self,
        render: ast::RenderBlock<'_>,
        element: QualifiedName,
        priority: (Origin, u32),
    ) -> Option<Template> {
        let span = render.to_untyped().span();
        let mut header = None;
        let mut body = None;
        let mut backdrop: Option<EcoVec<BoxItem>> = None;
        let mut ok = true;
        for part in render.parts() {
            if part.to_untyped().diagnosis().errors {
                ok = false;
                continue;
            }
            let name = part.property();
            if name.get().as_str() == BACKDROP_PART && part.namespace().is_none() {
                if backdrop.is_some() {
                    self.error(
                        name.span(),
                        eco_format!("the part `{}` is given twice", name.get()),
                        None,
                    );
                    ok = false;
                    continue;
                }
                let mut items = EcoVec::new();
                for expr in part.values() {
                    ok &= self.box_item(expr, &mut items);
                }
                backdrop = Some(items);
                continue;
            }
            let slot = match name.get().as_str() {
                "header" if part.namespace().is_none() => &mut header,
                "body" if part.namespace().is_none() => &mut body,
                _ => {
                    self.error(
                        name.span(),
                        eco_format!("a template has no part `{}`", name.get()),
                        Some("a template's parts are `header`, `body` and `backdrop`"),
                    );
                    ok = false;
                    continue;
                }
            };
            if slot.is_some() {
                self.error(
                    name.span(),
                    eco_format!("the part `{}` is given twice", name.get()),
                    None,
                );
                ok = false;
                continue;
            }
            let mut items = EcoVec::new();
            for expr in part.values() {
                ok &= self.push(expr, &mut items);
            }
            *slot = Some(items);
        }
        if !ok {
            return None;
        }
        if header.is_none() && body.is_none() && backdrop.is_none() {
            self.error(
                span,
                "this template has no parts",
                Some("write `body: ..;`"),
            );
            return None;
        }
        // A word is looked up where expansion looks: the element's
        // component, then the core.
        let mut words = Vec::new();
        for items in header.iter().chain(&body) {
            collect_words(items, &mut words);
        }
        for (key, at) in words {
            if !self.known_word(&element, &key) {
                self.error(
                    at,
                    eco_format!(
                        "no word `{key}` for `{element}`: neither its component nor the core \
                         gives one"
                    ),
                    Some("a component gives its words in its locale strings (SPEC §4.5)"),
                );
                ok = false;
            }
        }
        if !ok {
            return None;
        }
        let mut reads = EcoVec::new();
        let office = if header.is_some() {
            OfficeClass::HeaderBody
        } else {
            OfficeClass::Block
        };
        let mut office_native = office;
        for items in header.iter().chain(&body) {
            scan(items, &mut reads, &mut office_native);
        }
        let graphic = header.iter().chain(&body).any(|items| holds_graphic(items));
        let office = match graphic {
            true => OfficeClass::Graphic,
            false => office_native,
        };
        // A drawing is decoration, which no target reads: a field shown
        // only in a label is not read (SPEC §5.3, D-960-1 = B).
        if self.applies {
            let mut text = Vec::new();
            let mut labels = Vec::new();
            for items in header.iter().chain(&body) {
                text_fields(items, &mut text);
                label_fields(items, &mut labels);
            }
            // The element's number in a label, as a step's disc shows it,
            // is drawn and not read either (D-1644-1).
            let numbered = header.iter().chain(&body).any(|items| shows_number(items));
            let mut numbers = Vec::new();
            for items in header.iter().chain(&body) {
                label_numbers(items, &mut numbers);
            }
            for at in numbers.into_iter().filter(|_| !numbered) {
                self.report(
                    Diagnostic::warning(
                        at,
                        "this label shows the element's number, which is drawn but not read: a \
                         template's drawing is decoration",
                    )
                    .with_code(UNREAD_LABEL)
                    .with_hint(
                        "show it as text too, with `counter()`, so that a screen reader reads it",
                    ),
                );
            }
            for (field, at) in labels {
                if !text.contains(&field) {
                    self.report(
                        Diagnostic::warning(
                            at,
                            eco_format!(
                                "this label shows `{field}`, which is drawn but not read: a \
                                 template's drawing is decoration"
                            ),
                        )
                        .with_code(UNREAD_LABEL)
                        .with_hint(eco_format!(
                            "show it as text too, with `field({field})`, so that a screen \
                             reader reads it"
                        )),
                    );
                }
            }
        }
        // `slot(s, element)` takes from what the template's `slot(s)`
        // places, in its body (D-478-1): without them, the rest of the slot
        // would be kept but shown nowhere.
        let taken = taken_of(header.iter().chain(&body));
        if !taken.is_empty() {
            let mut plain = Vec::new();
            if let Some(items) = &body {
                plain_slots(items, &mut plain);
            }
            let missing: Vec<&Name> = taken
                .iter()
                .map(|(slot, _)| slot)
                .filter(|slot| body.is_none() || !plain.contains(slot))
                .collect();
            if let Some(slot) = missing.first() {
                let written = if slot.as_str() == BODY {
                    "slot()".into()
                } else {
                    eco_format!("slot({slot})")
                };
                self.error(
                    span,
                    eco_format!(
                        "this template places part of `{slot}` with `slot({slot}, ..)`, but not \
                         the rest with `{written}` in its body"
                    ),
                    Some("`slot(s, element)` takes its element's instances from what `slot(s)` places"),
                );
                return None;
            }
        }
        // The fields the backdrop's conditions read; its primitives read
        // none, and raise no Office class: a backdrop is drawn behind the
        // element's text, never as a picture of the element (SPEC §5.3).
        fn box_reads(items: &[BoxItem], reads: &mut EcoVec<Name>) {
            for item in items {
                if let BoxItem::If(cond, then, otherwise) = item {
                    cond.reads(reads);
                    box_reads(then, reads);
                    box_reads(otherwise, reads);
                }
            }
        }
        if let Some(items) = &backdrop {
            box_reads(items, &mut reads);
        }
        Some(Template {
            element,
            name: render.name().and_then(|n| Name::new(n.get())),
            priority,
            span,
            office,
            office_native,
            header,
            body,
            backdrop,
            reads,
        })
    }

    /// Compiles an item of a backdrop (SPEC §5.3): a graphic primitive whose
    /// points are in the element's border box, or primitives under a
    /// condition. Text, slots, fields and block primitives are an error.
    fn box_item(&self, expr: ast::Expr<'_>, out: &mut EcoVec<BoxItem>) -> bool {
        match expr {
            ast::Expr::Sequence(seq) => {
                let mut ok = true;
                for item in seq.items() {
                    ok &= self.box_item(item, out);
                }
                ok
            }
            ast::Expr::Guarded(guarded) => {
                let Some(cond) = self.cond(guarded.condition()) else {
                    return false;
                };
                let mut then = EcoVec::new();
                if !self.box_item(guarded.item(), &mut then) {
                    return false;
                }
                out.push(BoxItem::If(cond, then, EcoVec::new()));
                true
            }
            ast::Expr::Conditional(conditional) => {
                let Some(cond) = self.cond(conditional.condition()) else {
                    return false;
                };
                let mut then = EcoVec::new();
                let mut otherwise = EcoVec::new();
                let mut ok = self.box_item(conditional.if_body(), &mut then);
                if let Some(body) = conditional.else_body() {
                    ok &= self.box_item(body, &mut otherwise);
                }
                if ok {
                    out.push(BoxItem::If(cond, then, otherwise));
                }
                ok
            }
            ast::Expr::FuncCall(call) => match self.box_graphic(call, BoxOf::Backdrop) {
                Some(graphic) => {
                    out.push(BoxItem::Graphic(Box::new(graphic)));
                    true
                }
                None => false,
            },
            _ => {
                self.error(
                    expr.span(),
                    "a backdrop holds graphic primitives only",
                    Some(
                        "an element's text belongs in its header and body; a backdrop draws \
                         `shape`, `path`, `arrow` and `group` behind it",
                    ),
                );
                false
            }
        }
    }

    /// Compiles a primitive of a backdrop or of a page's backdrop.
    pub(super) fn box_graphic(&self, call: ast::FuncCall<'_>, of: BoxOf) -> Option<BoxGraphic> {
        let ast::Expr::Ident(callee) = call.callee() else {
            self.error(
                call.callee().span(),
                "a template calls its primitives by name",
                None,
            );
            return None;
        };
        let span = call.span();
        let name = callee.get().as_str();
        let label = of == BoxOf::Page && name == "label";
        if !label && !matches!(name, "shape" | "path" | "arrow" | "group") {
            self.error(
                callee.span(),
                eco_format!("a {} does not draw `{name}`", of.name()),
                Some(match of {
                    BoxOf::Backdrop => {
                        "a backdrop draws `shape`, `path`, `arrow` and `group`; an element's \
                         text belongs in its header and body"
                    }
                    BoxOf::Page => {
                        "a page's backdrop draws `shape`, `path`, `arrow`, `group` and `label`, \
                         and what the backdrop functions of packages give"
                    }
                }),
            );
            return None;
        }
        let mut positional = Vec::new();
        let mut classes = EcoVec::new();
        let mut closed = false;
        let mut smooth = false;
        let mut on_page = super::page_backdrop::OnPage::default();
        for arg in call.args().items() {
            match arg {
                ast::Arg::Pos(expr) => positional.push(expr),
                ast::Arg::Named(n) => {
                    let key = n.name().get();
                    let expr = n.expr();
                    match key.as_str() {
                        "of" | "region" | "rotate"
                            if of == BoxOf::Page && super::page_backdrop::takes(name, key) =>
                        {
                            self.page_argument(key, expr, &mut on_page)?;
                        }
                        "class" => {
                            let Some(Declared::Value(eval::Value::Str(text))) =
                                self.values.single(expr)
                            else {
                                self.error(
                                    expr.span(),
                                    "`class` takes class names in quotes, such as `class: \"tab\"`",
                                    None,
                                );
                                return None;
                            };
                            classes.extend(text.split_whitespace().map(EcoString::from));
                        }
                        "closed" | "smooth" if name == "path" => {
                            let Some(Declared::Value(eval::Value::Bool(b))) =
                                self.values.single(expr)
                            else {
                                self.error(
                                    expr.span(),
                                    eco_format!("`{key}` is `true` or `false`"),
                                    None,
                                );
                                return None;
                            };
                            if key.as_str() == "closed" {
                                closed = b;
                            } else {
                                smooth = b;
                            }
                        }
                        "label" if of == BoxOf::Backdrop => {
                            self.error(
                                n.name().span(),
                                "a backdrop takes no `label`",
                                Some("an element's text belongs in its header and body"),
                            );
                            return None;
                        }
                        _ => {
                            self.error(
                                n.name().span(),
                                eco_format!("a {}'s `{name}` has no argument `{key}`", of.name()),
                                None,
                            );
                            return None;
                        }
                    }
                }
                ast::Arg::Spread(spread) => {
                    self.error(
                        spread.span(),
                        eco_format!("a {}'s primitive takes no spread", of.name()),
                        None,
                    );
                    return None;
                }
            }
        }
        let mut children = EcoVec::new();
        let geometry = match name {
            "group" => {
                for expr in positional {
                    let ast::Expr::FuncCall(inner) = expr else {
                        self.error(expr.span(), "a `group` holds graphic primitives only", None);
                        return None;
                    };
                    children.push(self.box_graphic(inner, of)?);
                }
                BoxGeometry::Group
            }
            "label" => {
                let [at, text] = positional[..] else {
                    self.arity(
                        span,
                        "a backdrop's `label` takes a point and its text, such as \
                         `label((50%, 10mm), \"Do not write below\")`",
                    );
                    return None;
                };
                on_page.text = Some(self.page_text(text)?);
                BoxGeometry::Label(self.box_point(at, of)?)
            }
            "shape" => {
                let [geometry] = positional[..] else {
                    self.arity(
                        span,
                        "`shape` takes one geometry, such as `rect((0%, 0%), (100%, 100%))`",
                    );
                    return None;
                };
                self.box_geometry(geometry, of)?
            }
            _ => {
                let points = positional
                    .iter()
                    .map(|p| self.box_point(*p, of))
                    .collect::<Option<EcoVec<_>>>()?;
                if points.len() < 2 {
                    self.error(
                        span,
                        eco_format!("`{name}` needs two points or more, not {}", points.len()),
                        None,
                    );
                    return None;
                }
                if name == "arrow" {
                    BoxGeometry::Arrow(points)
                } else {
                    BoxGeometry::Path {
                        points,
                        closed,
                        smooth,
                    }
                }
            }
        };
        Some(BoxGraphic {
            name: Name::new(name).expect("an identifier"),
            geometry,
            classes,
            children,
            span,
            on_page,
        })
    }

    /// A shape's geometry in a backdrop: `rect(a, b)`, `circle(c, r)`,
    /// `ellipse(c, rx, ry)`, `polygon(..)` or `polyline(..)`; in a page's
    /// backdrop, `rect` takes a `radius:` too.
    fn box_geometry(&self, expr: ast::Expr<'_>, of: BoxOf) -> Option<BoxGeometry<eval::Length>> {
        let ast::Expr::FuncCall(call) = expr else {
            self.error(
                expr.span(),
                "a shape's geometry is `rect`, `circle`, `ellipse`, `polygon` or `polyline`",
                None,
            );
            return None;
        };
        let ast::Expr::Ident(callee) = call.callee() else {
            self.error(call.callee().span(), "a geometry is called by name", None);
            return None;
        };
        let mut args: Vec<ast::Expr<'_>> = Vec::new();
        let mut radius = None;
        for arg in call.args().items() {
            match arg {
                ast::Arg::Pos(e) => args.push(e),
                ast::Arg::Named(n)
                    if of == BoxOf::Page
                        && callee.get().as_str() == "rect"
                        && n.name().get().as_str() == "radius" =>
                {
                    radius = Some(self.box_len(n.expr(), of)?);
                }
                other => {
                    self.error(
                        other.span(),
                        eco_format!(
                            "a {}'s `{}` takes only points and radii",
                            of.name(),
                            callee.get()
                        ),
                        None,
                    );
                    return None;
                }
            }
        }
        let span = call.span();
        let geometry = match (callee.get().as_str(), &args[..]) {
            ("rect", [a, b]) => {
                let (a, b) = (self.box_point(*a, of)?, self.box_point(*b, of)?);
                match radius {
                    Some(radius) => BoxGeometry::RoundedRect(a, b, radius),
                    None => BoxGeometry::Rect(a, b),
                }
            }
            ("circle", [c, r]) => {
                BoxGeometry::Circle(self.box_point(*c, of)?, self.box_len(*r, of)?)
            }
            ("ellipse", [c, rx, ry]) => BoxGeometry::Ellipse(
                self.box_point(*c, of)?,
                self.box_len(*rx, of)?,
                self.box_len(*ry, of)?,
            ),
            ("polygon" | "polyline", points) => {
                let points = points
                    .iter()
                    .map(|p| self.box_point(*p, of))
                    .collect::<Option<EcoVec<_>>>()?;
                let least = if callee.get().as_str() == "polygon" {
                    3
                } else {
                    2
                };
                if points.len() < least {
                    self.error(
                        span,
                        eco_format!(
                            "a `{}` needs {least} points or more, not {}",
                            callee.get(),
                            points.len()
                        ),
                        None,
                    );
                    return None;
                }
                if callee.get().as_str() == "polygon" {
                    BoxGeometry::Polygon(points)
                } else {
                    BoxGeometry::Polyline(points)
                }
            }
            ("rect", _) => {
                return self
                    .arity(span, "`rect` takes two corners")
                    .then_some(BoxGeometry::Group);
            }
            ("circle", _) => {
                return self
                    .arity(span, "`circle` takes a centre and a radius")
                    .then_some(BoxGeometry::Group);
            }
            ("ellipse", _) => {
                return self
                    .arity(span, "`ellipse` takes a centre and two radii")
                    .then_some(BoxGeometry::Group);
            }
            (other, _) => {
                self.error(
                    callee.span(),
                    eco_format!("`{other}` is not a geometry function"),
                    Some("a shape's geometry is `rect`, `circle`, `ellipse`, `polygon` or `polyline`"),
                );
                return None;
            }
        };
        Some(geometry)
    }

    /// A point of a backdrop: `(x, y)`, each a ratio, a length or both.
    fn box_point(&self, expr: ast::Expr<'_>, of: BoxOf) -> Option<BoxPoint<eval::Length>> {
        if let ast::Expr::Array(array) = expr {
            let items: Option<Vec<ast::Expr<'_>>> = array
                .items()
                .map(|i| match i {
                    ast::ArrayItem::Pos(e) => Some(e),
                    ast::ArrayItem::Spread(_) => None,
                })
                .collect();
            if let Some([x, y]) = items.as_deref() {
                let (x, y) = (*x, *y);
                return Some((self.box_len(x, of)?, self.box_len(y, of)?));
            }
        }
        self.error(
            expr.span(),
            eco_format!(
                "a {}'s point is two coordinates, such as `(100% - 6pt, 50%)`",
                of.name()
            ),
            None,
        );
        None
    }

    /// A coordinate or radius of a backdrop: a ratio of the box, a length,
    /// or the two added or subtracted (`100% - 6pt`).
    fn box_len(&self, expr: ast::Expr<'_>, of: BoxOf) -> Option<BoxLen<eval::Length>> {
        match expr {
            ast::Expr::Parenthesized(p) => self.box_len(p.expr(), of),
            ast::Expr::Unary(unary) if unary.op() == ast::UnOp::Neg => {
                let a = self.box_len(unary.expr(), of)?;
                Some(BoxLen {
                    ratio: folio_component::Scalar::new(-a.ratio.get()),
                    length: eval::Length {
                        abs: a.length.abs * -1.0,
                        em: -a.length.em,
                        rem: -a.length.rem,
                    },
                })
            }
            ast::Expr::Binary(binary)
                if matches!(binary.op(), ast::BinOp::Add | ast::BinOp::Sub) =>
            {
                let a = self.box_len(binary.lhs(), of)?;
                let b = self.box_len(binary.rhs(), of)?;
                let sign = if binary.op() == ast::BinOp::Sub {
                    -1.0
                } else {
                    1.0
                };
                Some(BoxLen {
                    ratio: folio_component::Scalar::new(a.ratio.get() + sign * b.ratio.get()),
                    length: eval::Length {
                        abs: a.length.abs + b.length.abs * sign,
                        em: a.length.em + b.length.em * sign,
                        rem: a.length.rem + b.length.rem * sign,
                    },
                })
            }
            _ => match self.values.single(expr)? {
                Declared::Value(eval::Value::Ratio(r)) => Some(BoxLen {
                    ratio: folio_component::Scalar::new(r.get()),
                    length: eval::Length::default(),
                }),
                Declared::Value(eval::Value::Length(length)) => Some(BoxLen {
                    ratio: folio_component::Scalar::ZERO,
                    length,
                }),
                _ => {
                    self.error(
                        expr.span(),
                        eco_format!(
                            "a {}'s coordinate is a ratio of its box, a length, or both: \
                             `50%`, `6pt`, `100% - 6pt`",
                            of.name()
                        ),
                        Some(match of {
                            BoxOf::Backdrop => {
                                "a plain number has no unit in a backdrop, which has none"
                            }
                            BoxOf::Page => "a plain number has no unit in a page's backdrop",
                        }),
                    );
                    None
                }
            },
        }
    }

    /// Compiles the value of a `trailer` declaration (SPEC §5.1, §5.2) for
    /// `element`: its items, as the body of a template without a name.
    /// `None` after an error, which is reported, and for a value of no
    /// items.
    pub(super) fn trailer(
        &self,
        declaration: &folio_syntax::SyntaxNode,
        element: QualifiedName,
    ) -> Option<Template> {
        let declaration = declaration.cast::<ast::Declaration<'_>>()?;
        let span = declaration.to_untyped().span();
        let mut items = EcoVec::new();
        let mut ok = true;
        for expr in declaration.values() {
            ok &= self.push(expr, &mut items);
        }
        if !ok || items.is_empty() {
            return None;
        }
        if !taken_of([&items]).is_empty() {
            self.error(
                span,
                "a trailer cannot place part of a slot with `slot(s, element)`",
                Some("`slot(s, element)` belongs in a render template's body"),
            );
            return None;
        }
        let mut reads = EcoVec::new();
        let mut office = OfficeClass::Block;
        scan(&items, &mut reads, &mut office);
        // A trailer is text set at the end of a line (SPEC §5.2), which
        // draws no graphics, as it shows no images.
        if holds_graphic(&items) && self.applies {
            self.report(
                Diagnostic::warning(
                    span,
                    "a trailer shows text, so its graphic primitives are left out",
                )
                .with_hint("draw them in a render template's header or body"),
            );
        }
        Some(Template {
            element,
            name: None,
            priority: (Origin::Default, 0),
            span,
            office,
            office_native: office,
            header: None,
            body: Some(items),
            backdrop: None,
            reads,
        })
    }

    /// Compiles an item, and adds what it gives to `out`. `false` after an
    /// error, which is reported.
    fn push(&self, expr: ast::Expr<'_>, out: &mut EcoVec<Item>) -> bool {
        match expr {
            ast::Expr::Str(s) => out.push(Item::Text(s.get())),
            ast::Expr::Sequence(seq) => {
                let mut ok = true;
                for item in seq.items() {
                    ok &= self.push(item, out);
                }
                return ok;
            }
            ast::Expr::TemplateBlock(block) => {
                let mut ok = true;
                for item in block.items() {
                    ok &= self.push(item, out);
                }
                return ok;
            }
            ast::Expr::Guarded(guarded) => {
                let Some(cond) = self.cond(guarded.condition()) else {
                    return false;
                };
                let mut then = EcoVec::new();
                if !self.push(guarded.item(), &mut then) {
                    return false;
                }
                out.push(Item::If(cond, then, EcoVec::new()));
            }
            ast::Expr::Conditional(conditional) => {
                let Some(cond) = self.cond(conditional.condition()) else {
                    return false;
                };
                let mut then = EcoVec::new();
                let mut otherwise = EcoVec::new();
                let mut ok = self.push(conditional.if_body(), &mut then);
                if let Some(body) = conditional.else_body() {
                    ok &= self.push(body, &mut otherwise);
                }
                if !ok {
                    return false;
                }
                out.push(Item::If(cond, then, otherwise));
            }
            ast::Expr::FuncCall(call) => return self.call(call, out),
            ast::Expr::Ident(ident) => {
                let name = ident.get();
                self.error(
                    ident.span(),
                    eco_format!("`{name}` is not a template item"),
                    Some(if is_primitive(name) {
                        "call it: write `name(..)`"
                    } else {
                        "write text in quotes, or use a primitive"
                    }),
                );
                return false;
            }
            // A token or a literal: its value as text.
            other => {
                let Some(value) = self.values.single(other) else {
                    return false;
                };
                match text_of(&value) {
                    Some(text) => out.push(Item::Text(text)),
                    None => {
                        self.error(
                            other.span(),
                            "this is not text or a template primitive",
                            Some(&format!("a template is built from {PRIMITIVES}")),
                        );
                        return false;
                    }
                }
            }
        }
        true
    }

    /// Compiles a call of a primitive.
    fn call(&self, call: ast::FuncCall<'_>, out: &mut EcoVec<Item>) -> bool {
        let ast::Expr::Ident(callee) = call.callee() else {
            self.error(
                call.callee().span(),
                "a template calls its primitives by name",
                None,
            );
            return false;
        };
        let span = call.span();
        let name = callee.get().as_str();
        let args: Vec<ast::Arg<'_>> = call.args().items().collect();
        let mut positional = Vec::new();
        let mut named = Vec::new();
        for arg in &args {
            match *arg {
                ast::Arg::Pos(expr) => positional.push(expr),
                ast::Arg::Named(n) => named.push(n),
                ast::Arg::Spread(spread) => {
                    self.error(
                        spread.span(),
                        "a template primitive takes no spread arguments",
                        None,
                    );
                    return false;
                }
            }
        }
        if GRAPHICS.contains(&name) {
            return self.graphic(name, span, &positional, &named, out);
        }
        let allowed: &[&str] = match name {
            "grid" => &["columns"],
            "image" => &["width", "alt"],
            _ => &[],
        };
        for n in &named {
            if !allowed.contains(&n.name().get().as_str()) {
                self.error(
                    n.name().span(),
                    eco_format!("`{name}` has no argument `{}`", n.name().get()),
                    None,
                );
                return false;
            }
        }
        let named_value = |key: &str| {
            named
                .iter()
                .find(|n| n.name().get().as_str() == key)
                .map(|n| n.expr())
        };
        // The items of every positional argument, in order.
        let all = |out: &mut EcoVec<Item>| {
            let mut ok = true;
            for &expr in &positional {
                ok &= self.push(expr, out);
            }
            ok
        };
        let item = match name {
            "row" | "stack" | "grid" => {
                let mut cells = EcoVec::new();
                for &expr in &positional {
                    let mut cell = EcoVec::new();
                    if !self.push(expr, &mut cell) {
                        return false;
                    }
                    cells.push(cell);
                }
                let columns = match named_value("columns") {
                    Some(expr) => Some(match self.value(expr) {
                        Some(value) => value,
                        None => return false,
                    }),
                    None => None,
                };
                let layout = match name {
                    "row" => Layout::Row,
                    "stack" => Layout::Stack,
                    _ => Layout::Grid,
                };
                Item::Layout(layout, cells, columns, span)
            }
            "box" | "strong" | "emph" | "badge" | "align-start" | "align-center" | "align-end" => {
                let mut items = EcoVec::new();
                if !all(&mut items) {
                    return false;
                }
                match name {
                    "box" => Item::Box(items),
                    "strong" => Item::Inline(Inline::Strong, items),
                    "emph" => Item::Inline(Inline::Emph, items),
                    "badge" => Item::Inline(Inline::Badge, items),
                    "align-start" => Item::Align("start", items, span),
                    "align-center" => Item::Align("center", items, span),
                    _ => Item::Align("end", items, span),
                }
            }
            "slot" => {
                // `slot(body, markscheme-note)`: only the instances of
                // one element in the slot (D-478-1).
                if let [slot_expr, element_expr] = positional[..] {
                    let Some(slot) = self.ident(slot_expr, "slot") else {
                        return false;
                    };
                    if !self.check_slot(&slot, span) {
                        return false;
                    }
                    if self.schema.is_some_and(|s| s.kind == ElementKind::Inline) {
                        self.error(
                            span,
                            "`slot` with an element places blocks, which an inline element's \
                             template cannot",
                            Some("write `slot(..)` with one name in an inline element's template"),
                        );
                        return false;
                    }
                    let Some(element) = self.slot_element(element_expr) else {
                        return false;
                    };
                    out.push(Item::Slot(slot, Some(element)));
                    return true;
                }
                let slot = match positional[..] {
                    [] => Name::new(BODY).expect("an identifier"),
                    [expr] => match self.ident(expr, "slot") {
                        Some(name) => name,
                        None => return false,
                    },
                    _ => {
                        return self.arity(
                            span,
                            "`slot` takes a slot name, or none for the body, and an element \
                             to place only its instances",
                        );
                    }
                };
                if !self.check_slot(&slot, span) {
                    return false;
                }
                Item::Slot(slot, None)
            }
            "field" => {
                let [expr] = positional[..] else {
                    return self.arity(span, "`field` takes one field name");
                };
                let Some(field) = self.ident(expr, "field") else {
                    return false;
                };
                if !self.check_field(&field, expr.span()) {
                    return false;
                }
                Item::Field(field)
            }
            "word" => {
                let [expr] = positional[..] else {
                    return self.arity(span, "`word` takes one key, such as `word(total-for)`");
                };
                let Some(key) = self.ident(expr, "word") else {
                    return false;
                };
                // Checked against the element once the template is
                // compiled ([`Self::template`]).
                Item::Word(key, expr.span())
            }
            "counter" | "term" => {
                if !positional.is_empty() {
                    return self.arity(span, &format!("`{name}` takes no arguments"));
                }
                if name == "counter" {
                    Item::Counter
                } else {
                    Item::Term
                }
            }
            "text" => {
                let [expr] = positional[..] else {
                    return self.arity(span, "`text` takes one string");
                };
                let Some(value) = self.values.single(expr) else {
                    return false;
                };
                match text_of(&value) {
                    Some(text) => Item::Text(text),
                    None => {
                        self.error(expr.span(), "`text` takes a string", None);
                        return false;
                    }
                }
            }
            "rule" => {
                let stroke = match positional[..] {
                    [] => None,
                    [expr] => match self.value(expr) {
                        Some(value) => {
                            if let Err(message) = super::value::check_rule(&value) {
                                self.error(
                                    expr.span(),
                                    eco_format!("wrong value for `rule`: {message}"),
                                    None,
                                );
                                return false;
                            }
                            Some(value)
                        }
                        None => return false,
                    },
                    _ => {
                        return self.arity(
                            span,
                            "`rule` takes one border, such as `rule(0.4pt)` or `rule(1pt dashed $accent)`",
                        );
                    }
                };
                Item::Rule(stroke, span)
            }
            "space" => {
                let [expr] = positional[..] else {
                    return self.arity(span, "`space` takes one length");
                };
                let Some(value) = self.value(expr) else {
                    return false;
                };
                if let Err(message) = super::value::check_space(&value) {
                    self.error(
                        expr.span(),
                        eco_format!("wrong value for `space`: {message}"),
                        None,
                    );
                    return false;
                }
                Item::Space(value, span)
            }
            "image" => {
                let [expr] = positional[..] else {
                    return self.arity(span, "`image` takes the path of an image of the project");
                };
                let Some(Declared::Value(eval::Value::Str(path))) = self.values.single(expr) else {
                    self.error(expr.span(), "`image` takes a path in quotes", None);
                    return false;
                };
                let width = match named_value("width") {
                    Some(expr) => Some(match self.value(expr) {
                        Some(value) => {
                            if let Err(message) = super::value::check_width(&value) {
                                self.error(
                                    expr.span(),
                                    eco_format!("wrong value for `width`: {message}"),
                                    None,
                                );
                                return false;
                            }
                            value
                        }
                        None => return false,
                    }),
                    None => None,
                };
                let alt = match named_value("alt") {
                    Some(expr) => match self.values.single(expr) {
                        Some(Declared::Value(eval::Value::Str(alt))) => Some(alt),
                        Some(_) => {
                            self.error(expr.span(), "`alt` takes a description in quotes", None);
                            return false;
                        }
                        None => return false,
                    },
                    None => None,
                };
                Item::Image(path, width, alt, span)
            }
            _ => {
                self.error(
                    callee.span(),
                    eco_format!("`{name}` is not a template primitive"),
                    Some(&format!("a template is built from {PRIMITIVES}")),
                );
                return false;
            }
        };
        out.push(item);
        true
    }

    /// Compiles a call of a graphic primitive (SPEC §9.1): its arguments
    /// evaluated as stylesheet values, geometry functions such as
    /// `circle((0, 0), 1)` called, and the fields they give checked as
    /// content's are; a group's arguments are the primitives it holds.
    fn graphic(
        &self,
        name: &str,
        span: Span,
        positional: &[ast::Expr<'_>],
        named: &[ast::Named<'_>],
        out: &mut EcoVec<Item>,
    ) -> bool {
        // `label((x, y), "text")`: its point, and its text as its body.
        let mut label = None;
        let mut at = None;
        let mut positional = positional;
        if name == "label" {
            let [_, text] = positional[..] else {
                return self.arity(
                    span,
                    "`label` takes a point and its text: `label((0, 1), \"x\")` or \
                     `label((0, 1), field(title))`",
                );
            };
            let Some(source) = self.label_source(text) else {
                return false;
            };
            label = Some(source);
            at = Some(positional[0]);
            positional = &[];
        }
        let mut classes = EcoVec::new();
        let mut unit = None;
        let mut args = EcoVec::new();
        // A label's point is its field `at`.
        if let Some(expr) = at {
            let Some(value) = self
                .values
                .single(expr)
                .and_then(|v| self.graphic_value(v, expr.span()))
            else {
                return false;
            };
            args.push(eval::Arg {
                span: expr.span(),
                name: Some("at".into()),
                scope: None,
                value,
                spelling: None,
            });
        }
        for n in named {
            let key = n.name().get();
            let expr = n.expr();
            match key.as_str() {
                "class" => {
                    let Some(Declared::Value(eval::Value::Str(text))) = self.values.single(expr)
                    else {
                        self.error(
                            expr.span(),
                            "`class` takes class names in quotes, such as `class: \"dot\"`",
                            None,
                        );
                        return false;
                    };
                    classes.extend(text.split_whitespace().map(EcoString::from));
                }
                "unit" => {
                    let Some(value) = self.values.single(expr) else {
                        return false;
                    };
                    match value {
                        Declared::Value(eval::Value::Length(length)) if unit_fits(&length) => {
                            unit = Some(length);
                        }
                        _ => {
                            self.error(
                                expr.span(),
                                "a drawing's `unit` is a positive length of at most 1000pt or \
                                 100em, such as `1em`",
                                None,
                            );
                            return false;
                        }
                    }
                }
                "label" if name != "label" && name != "group" => {
                    let Some(source) = self.label_source(expr) else {
                        return false;
                    };
                    label = Some(source);
                }
                _ if name == "group" => {
                    self.error(
                        n.name().span(),
                        eco_format!("`group` has no argument `{key}`"),
                        Some("a group takes the primitives it holds, `class` and `unit`"),
                    );
                    return false;
                }
                _ => {
                    let Some(value) = self
                        .values
                        .single(expr)
                        .and_then(|v| self.graphic_value(v, expr.span()))
                    else {
                        return false;
                    };
                    args.push(eval::Arg {
                        span: n.span(),
                        name: Some(key.clone()),
                        scope: None,
                        value,
                        spelling: None,
                    });
                }
            }
        }
        let mut children = EcoVec::new();
        for &expr in positional {
            if name == "group" {
                // A group holds primitives, which may be given one after
                // another as a template's items are.
                let mut items = EcoVec::new();
                if !self.push(expr, &mut items) {
                    return false;
                }
                for item in items {
                    match item {
                        Item::Graphic(graphic) if graphic.unit.is_some() => {
                            self.error(
                                expr.span(),
                                "a primitive in a group is drawn in the group's unit",
                                Some("give `unit:` to the group"),
                            );
                            return false;
                        }
                        Item::Graphic(graphic) => children.push(*graphic),
                        _ => {
                            self.error(
                                expr.span(),
                                "a `group` holds graphic primitives only",
                                Some("put text beside the group, in the template around it"),
                            );
                            return false;
                        }
                    }
                }
                continue;
            }
            let Some(value) = self
                .values
                .single(expr)
                .and_then(|v| self.graphic_value(v, expr.span()))
            else {
                return false;
            };
            args.push(eval::Arg {
                span: expr.span(),
                name: None,
                scope: None,
                value,
                spelling: None,
            });
        }
        let primitive = QualifiedName::unqualified(Name::new(name).expect("an identifier"));
        let fields = if name == "group" {
            eval::Dict::new()
        } else {
            match eval::template_fields(&primitive, eval::Args::new(span, args)) {
                Ok(fields) => fields,
                Err(error) => {
                    self.report(error.into());
                    return false;
                }
            }
        };
        out.push(Item::Graphic(Box::new(Graphic {
            name: primitive.name,
            fields,
            classes,
            unit,
            children,
            label,
            span,
        })));
        true
    }

    /// The text of a label of a page's backdrop: text in quotes.
    fn page_text(&self, expr: ast::Expr<'_>) -> Option<EcoString> {
        match self.values.single(expr)? {
            Declared::Value(eval::Value::Str(text)) => Some(text),
            _ => {
                self.error(
                    expr.span(),
                    "the text of a backdrop's label is text in quotes",
                    Some("a page's backdrop is the same on every page of its master"),
                );
                None
            }
        }
    }

    /// A label's text: text in quotes, `field(name)`, a field of the
    /// element, or `counter()` and `marker()`, its number and marker
    /// (D-1644-1). `counter` may name the element's own counter, which is
    /// the element's name: `counter(step)` in `step`'s template.
    fn label_source(&self, expr: ast::Expr<'_>) -> Option<LabelSource> {
        // A drawing of page furniture is of no element (D-2058-1).
        if self.schema.is_none() {
            return match self.values.single(expr)? {
                Declared::Value(eval::Value::Str(text)) => Some(LabelSource::Text(text)),
                _ => {
                    self.error(
                        expr.span(),
                        "the text of a label in a header or footer is text in quotes",
                        Some(
                            "print a field or a number beside the drawing, or in a \
                             `piece(..)` with it",
                        ),
                    );
                    None
                }
            };
        }
        if let ast::Expr::FuncCall(call) = expr
            && let ast::Expr::Ident(callee) = call.callee()
            && matches!(callee.get().as_str(), "counter" | "marker")
        {
            let args: Vec<_> = call.args().items().collect();
            let marker = callee.get().as_str() == "marker";
            match args[..] {
                [] => {}
                [ast::Arg::Pos(name)] if !marker => {
                    let own = self.schema.map(|s| s.name.as_str());
                    let named = match name {
                        ast::Expr::Ident(i) => Some(i.get().clone()),
                        _ => None,
                    };
                    if named.is_none() || named.as_deref() != own {
                        self.error(
                            name.span(),
                            "a label shows the element's own number",
                            Some(match own {
                                Some(own) => format!("write `counter()` or `counter({own})`"),
                                None => "write `counter()`".into(),
                            })
                            .as_deref(),
                        );
                        return None;
                    }
                }
                _ => {
                    let message = if marker {
                        "`marker` takes no arguments"
                    } else {
                        "`counter` takes no arguments, or the element's own name"
                    };
                    self.arity(call.span(), message);
                    return None;
                }
            }
            return Some(if marker {
                LabelSource::Marker
            } else {
                LabelSource::Number
            });
        }
        if let ast::Expr::FuncCall(call) = expr
            && matches!(call.callee(), ast::Expr::Ident(i) if i.get() == "field")
        {
            let args: Vec<_> = call.args().items().collect();
            let [ast::Arg::Pos(name)] = args[..] else {
                self.arity(call.span(), "`field` takes one field name");
                return None;
            };
            let field = self.ident(name, "field")?;
            if !self.check_field(&field, name.span()) {
                return None;
            }
            return Some(LabelSource::Field(field));
        }
        match self.values.single(expr)? {
            Declared::Value(eval::Value::Str(text)) => Some(LabelSource::Text(text)),
            _ => {
                self.error(
                    expr.span(),
                    "a label's text is text in quotes, a field, `field(title)`, or the \
                     element's number, `counter()` or `marker()`",
                    None,
                );
                None
            }
        }
    }

    /// A graphic primitive's argument as a value of the expression
    /// language: a geometry function's call (`rect((0, 0), (1, 1))`) gives
    /// the value it gives in content; a keyword is no value.
    fn graphic_value(&self, value: Declared, span: Span) -> Option<eval::Value> {
        match value {
            Declared::Value(value) => Some(value),
            Declared::List(items) => items
                .into_iter()
                .map(|item| self.graphic_value(item, span))
                .collect::<Option<eval::Array>>()
                .map(eval::Value::Array),
            Declared::Call(function, args) => {
                let mut items = EcoVec::new();
                for arg in args {
                    items.push(eval::Arg {
                        span,
                        name: None,
                        scope: None,
                        value: self.graphic_value(arg, span)?,
                        spelling: None,
                    });
                }
                match eval::geometry_value(function.as_str(), eval::Args::new(span, items)) {
                    Some(Ok(value)) => Some(value),
                    Some(Err(error)) => {
                        self.report(error.into());
                        None
                    }
                    None => {
                        self.error(
                            span,
                            eco_format!("`{function}` is not a geometry function"),
                            Some(
                                "a shape's geometry is `rect`, `circle`, `ellipse`, `polygon` \
                                 or `polyline`",
                            ),
                        );
                        None
                    }
                }
            }
            Declared::Keyword(word) => {
                self.error(
                    span,
                    eco_format!("`{word}` is no value a graphic primitive takes"),
                    Some("points are written `(x, y)`, numbers as numbers"),
                );
                None
            }
        }
    }

    /// The value of an argument written as a stylesheet value: one item,
    /// or several written one after another (`1pt dashed $accent`).
    fn value(&self, expr: ast::Expr<'_>) -> Option<Declared> {
        match expr {
            ast::Expr::Sequence(seq) => {
                let items: Option<EcoVec<Declared>> =
                    seq.items().map(|item| self.values.single(item)).collect();
                items.map(Declared::List)
            }
            _ => self.values.single(expr),
        }
    }

    /// The name an argument gives: a bare word.
    fn ident(&self, expr: ast::Expr<'_>, primitive: &str) -> Option<Name> {
        match expr {
            ast::Expr::Ident(ident) => Name::new(ident.get()),
            _ => {
                self.error(
                    expr.span(),
                    eco_format!("`{primitive}` takes a name, without quotes"),
                    None,
                );
                None
            }
        }
    }

    /// The element `slot(s, element)` names: `exam.markscheme-note`, or an
    /// unqualified name resolved in the namespace of the template's
    /// element first, then as a built-in element, then through the
    /// lockfile's bindings, as content resolves it. `None` after an error,
    /// which is reported.
    fn slot_element(&self, expr: ast::Expr<'_>) -> Option<QualifiedName> {
        let written = match expr {
            ast::Expr::Ident(ident) => QualifiedName::new(ident.get()),
            ast::Expr::FieldAccess(access) => match access.target() {
                ast::Expr::Ident(namespace) => {
                    QualifiedName::new(&format!("{}.{}", namespace.get(), access.field().get()))
                }
                _ => None,
            },
            _ => None,
        };
        let Some(written) = written else {
            self.error(
                expr.span(),
                "`slot` takes an element's name second, without quotes",
                None,
            );
            return None;
        };
        let host = crate::db::component_host(self.db, self.values.project).as_ref();
        // The component whose element the template renders.
        let own = self
            .schema
            .filter(|_| written.namespace.is_none())
            .and_then(|schema| {
                host?
                    .components()
                    .find(|c| c.element(schema.name.as_str()) == Some(schema))
                    .map(|c| c.manifest.namespace())
            });
        // It places blocks: an inline element stands in its line.
        let inline = |kind: ElementKind, name: &QualifiedName| {
            if kind == ElementKind::Inline {
                self.error(
                    expr.span(),
                    eco_format!(
                        "`{name}` is an inline element, which `slot` cannot take out of its line"
                    ),
                    None,
                );
                return None;
            }
            Some(name.clone())
        };
        if let (Some(namespace), Some(host)) = (own, host) {
            let qualified = QualifiedName::qualified(namespace, written.name.clone());
            if let Ok(resolved) = host.element(&qualified) {
                return inline(resolved.item.kind, &qualified);
            }
        }
        if written.namespace.is_none()
            && let Some(builtin) = crate::model::builtin(written.name.as_str())
        {
            return inline(builtin.schema.kind, &written);
        }
        match host.map(|h| h.element(&written)) {
            Some(Ok(resolved)) => inline(
                resolved.item.kind,
                &QualifiedName::qualified(
                    resolved.component.manifest.namespace(),
                    written.name.clone(),
                ),
            ),
            _ => {
                self.error(
                    expr.span(),
                    eco_format!("unknown element `{written}`, so `slot` would place nothing"),
                    None,
                );
                None
            }
        }
    }

    /// Checks that the element has a slot, a content field or a body of
    /// this name.
    fn check_slot(&self, name: &Name, span: Span) -> bool {
        let Some(schema) = self.schema else {
            return true;
        };
        let found = if name.as_str() == BODY {
            !matches!(schema.body, Body::None | Body::Slots(_))
        } else {
            matches!(&schema.body, Body::Slots(slots) if slots.iter().any(|s| &s.name == name))
                || schema
                    .fields
                    .iter()
                    .any(|f| &f.name == name && f.ty == FieldType::Content)
        };
        if !found {
            let what = if name.as_str() == BODY {
                eco_format!("`{}` has no body of its own", schema.name)
            } else {
                eco_format!("`{}` has no slot or content field `{name}`", schema.name)
            };
            let slots: Vec<String> = match &schema.body {
                Body::Slots(slots) => slots.iter().map(|s| format!("`{}`", s.name)).collect(),
                _ => Vec::new(),
            };
            let hint = (!slots.is_empty()).then(|| format!("its slots are {}", slots.join(", ")));
            self.error(span, what, hint.as_deref());
        }
        found
    }

    /// Whether the core, or the component of `element`, gives a word for
    /// `key` in some language: what expansion can find.
    fn known_word(&self, element: &QualifiedName, key: &Name) -> bool {
        crate::locale::word(&folio_text::Lang::english(), key.as_str()).is_some()
            || element.namespace.is_some()
                && crate::db::component_host(self.db, self.values.project)
                    .as_ref()
                    .and_then(|host| host.element(element).ok())
                    .is_some_and(|resolved| {
                        resolved
                            .component
                            .declarations
                            .locale_strings
                            .iter()
                            .any(|s| s.key == *key)
                    })
    }

    /// Checks that the element has a field of this name.
    fn check_field(&self, name: &Name, span: Span) -> bool {
        let Some(schema) = self.schema else {
            return true;
        };
        if schema.fields.iter().any(|f| &f.name == name)
            || matches!(&schema.body, Body::Slots(slots) if slots.iter().any(|s| &s.name == name))
            || self.is_computed(schema, name)
            // What the document says of itself (D-2053-1), any name.
            || crate::model::builtin("doc").is_some_and(|doc| std::ptr::eq(schema, &doc.schema))
        {
            return true;
        }
        self.error(
            span,
            eco_format!("`{}` has no field `{name}`", schema.name),
            None,
        );
        false
    }

    /// Whether the component whose element `schema` is computes a field
    /// of it named `name` (SPEC §3.2, D-477-1).
    fn is_computed(&self, schema: &ElementSchema, name: &Name) -> bool {
        crate::db::component_host(self.db, self.values.project)
            .as_ref()
            .is_some_and(|host| {
                host.components().any(|c| {
                    c.element(schema.name.as_str()) == Some(schema)
                        && c.computed_field(schema.name.as_str(), name.as_str())
                            .is_some()
                })
            })
    }

    /// Compiles a condition.
    fn cond(&self, expr: ast::Expr<'_>) -> Option<Cond> {
        Some(match expr {
            ast::Expr::Parenthesized(p) => return self.cond(p.expr()),
            ast::Expr::FuncCall(call) if matches!(call.callee(), ast::Expr::Ident(i) if i.get() == "field") =>
            {
                let args: Vec<_> = call.args().items().collect();
                let [ast::Arg::Pos(expr)] = args[..] else {
                    self.arity(call.span(), "`field` takes one field name");
                    return None;
                };
                let name = self.ident(expr, "field")?;
                if !self.check_field(&name, expr.span()) {
                    return None;
                }
                Cond::Field(name)
            }
            ast::Expr::FuncCall(call) if matches!(call.callee(), ast::Expr::Ident(i) if is_primitive(i.get())) =>
            {
                self.error(
                    call.span(),
                    "a template's condition reads fields only",
                    Some("test a field: `if field(title) { .. }`"),
                );
                return None;
            }
            ast::Expr::Unary(unary) if unary.op() == ast::UnOp::Not => {
                Cond::Not(Box::new(self.cond(unary.expr())?))
            }
            ast::Expr::Binary(binary) => {
                use ast::BinOp::*;
                let op = binary.op();
                if !matches!(op, And | Or | Eq | Neq | Lt | Leq | Gt | Geq) {
                    // Arithmetic on literals only.
                    return self.literal(expr);
                }
                let lhs = self.cond(binary.lhs())?;
                let rhs = self.cond(binary.rhs())?;
                Cond::Binary(op, Box::new(lhs), Box::new(rhs))
            }
            // `field(difficulty) == extension` compares with a string.
            ast::Expr::Ident(ident) => Cond::Value(eval::Value::Str(ident.get().clone())),
            _ => return self.literal(expr),
        })
    }

    /// A literal of a condition, evaluated once.
    fn literal(&self, expr: ast::Expr<'_>) -> Option<Cond> {
        match self.values.single(expr)? {
            Declared::Value(value) => Some(Cond::Value(value)),
            Declared::Keyword(word) => Some(Cond::Value(eval::Value::Str(word.as_str().into()))),
            _ => {
                self.error(expr.span(), "a condition compares single values", None);
                None
            }
        }
    }

    fn arity(&self, span: Span, message: &str) -> bool {
        self.error(span, message, None);
        false
    }

    pub(super) fn error(&self, span: Span, message: impl Into<EcoString>, hint: Option<&str>) {
        let mut diagnostic = Diagnostic::error(span, message);
        if let Some(hint) = hint {
            diagnostic = diagnostic.with_hint(hint);
        }
        self.report(diagnostic);
    }

    /// Reports a diagnostic, naming the component and the place when the
    /// template is a component's: its values know which (#777).
    pub(super) fn report(&self, diagnostic: Diagnostic) {
        if self.values.quiet {
            return;
        }
        let diagnostic = match &self.values.sheet {
            Some(text) => text.locate(diagnostic),
            None => diagnostic,
        };
        diag::report(self.db, diagnostic);
    }
}

/// Whether a name is a primitive of templates.
fn is_primitive(name: &str) -> bool {
    matches!(
        name,
        "row"
            | "stack"
            | "grid"
            | "box"
            | "rule"
            | "slot"
            | "field"
            | "counter"
            | "term"
            | "word"
            | "text"
            | "strong"
            | "emph"
            | "badge"
            | "image"
            | "space"
            | "align-start"
            | "align-center"
            | "align-end"
    ) || GRAPHICS.contains(&name)
}

/// A literal value as the text it shows, if it is text or a number.
fn text_of(value: &Declared) -> Option<EcoString> {
    match value {
        Declared::Value(eval::Value::Str(s)) => Some(s.clone()),
        Declared::Value(v @ (eval::Value::Int(_) | eval::Value::Float(_))) => Some(v.repr()),
        _ => None,
    }
}

/// The slots items place whole, with `slot(s)`.
fn plain_slots(items: &[Item], out: &mut Vec<Name>) {
    for item in items {
        match item {
            Item::Slot(slot, None) => out.push(slot.clone()),
            Item::Inline(_, inner) | Item::Box(inner) | Item::Align(_, inner, _) => {
                plain_slots(inner, out);
            }
            Item::Layout(_, cells, _, _) => {
                for cell in cells {
                    plain_slots(cell, out);
                }
            }
            Item::If(_, then, otherwise) => {
                plain_slots(then, out);
                plain_slots(otherwise, out);
            }
            _ => {}
        }
    }
}

/// Sets what each plain `slot(s)` of an expansion leaves out: the
/// instances that a `slot(s, element)` the expansion holds places
/// (D-478-1). Only what the expansion holds counts: a `slot(s, element)`
/// in a condition that fails, or in a block that is hidden, takes nothing,
/// and one whose plain `slot(s)` the expansion does not hold places
/// nothing, as the slot it takes from is not placed.
fn fill_except(expansion: &mut Expansion) {
    fn plain(pieces: &[Piece], out: &mut Vec<Name>) {
        for piece in pieces {
            match piece {
                Piece::Slot {
                    name, only: None, ..
                } => out.push(name.clone()),
                Piece::Block(block) => plain(&block.children, out),
                _ => {}
            }
        }
    }
    fn prune(pieces: &mut EcoVec<Piece>, plain: &[Name]) {
        pieces.retain(|piece| {
            !matches!(piece, Piece::Slot { name, only: Some(_), .. } if !plain.contains(name))
        });
        for piece in pieces.make_mut() {
            if let Piece::Block(block) = piece {
                prune(&mut block.children, plain);
            }
        }
    }
    fn taken(pieces: &[Piece], out: &mut Vec<(Name, QualifiedName)>) {
        for piece in pieces {
            match piece {
                Piece::Slot {
                    name,
                    only: Some(element),
                    ..
                } => out.push((name.clone(), element.clone())),
                Piece::Block(block) => taken(&block.children, out),
                _ => {}
            }
        }
    }
    fn fill(pieces: &mut EcoVec<Piece>, taken: &[(Name, QualifiedName)]) {
        for piece in pieces.make_mut() {
            match piece {
                Piece::Slot {
                    name,
                    only: None,
                    except,
                    ..
                } => {
                    *except = taken
                        .iter()
                        .filter(|(slot, _)| slot == name)
                        .map(|(_, element)| element.clone())
                        .collect();
                }
                Piece::Block(block) => fill(&mut block.children, taken),
                _ => {}
            }
        }
    }
    let mut placed = Vec::new();
    if let Some(header) = &expansion.header {
        plain(&header.items, &mut placed);
    }
    if let Some(body) = &expansion.body {
        plain(body, &mut placed);
    }
    if let Some(header) = &mut expansion.header {
        prune(&mut header.items, &placed);
    }
    if let Some(body) = &mut expansion.body {
        prune(body, &placed);
    }
    let mut all = Vec::new();
    if let Some(header) = &expansion.header {
        taken(&header.items, &mut all);
    }
    if let Some(body) = &expansion.body {
        taken(body, &mut all);
    }
    if all.is_empty() {
        return;
    }
    if let Some(header) = &mut expansion.header {
        fill(&mut header.items, &all);
    }
    if let Some(body) = &mut expansion.body {
        fill(body, &all);
    }
}

/// The elements the `slot(s, element)` among items take from slot `s`.
fn taken_of<'a>(
    parts: impl IntoIterator<Item = &'a EcoVec<Item>>,
) -> EcoVec<(Name, QualifiedName)> {
    fn walk(items: &[Item], out: &mut EcoVec<(Name, QualifiedName)>) {
        for item in items {
            match item {
                Item::Slot(slot, Some(element)) => {
                    let pair = (slot.clone(), element.clone());
                    if !out.contains(&pair) {
                        out.push(pair);
                    }
                }
                Item::Inline(_, inner) | Item::Box(inner) | Item::Align(_, inner, _) => {
                    walk(inner, out);
                }
                Item::Layout(_, cells, _, _) => {
                    for cell in cells {
                        walk(cell, out);
                    }
                }
                Item::If(_, then, otherwise) => {
                    walk(then, out);
                    walk(otherwise, out);
                }
                _ => {}
            }
        }
    }
    let mut out = EcoVec::new();
    for items in parts {
        walk(items, &mut out);
    }
    out
}

/// Collects the words items show, with where each is written.
fn collect_words(items: &[Item], out: &mut Vec<(Name, Span)>) {
    for item in items {
        match item {
            Item::Word(key, at) => out.push((key.clone(), *at)),
            Item::Inline(_, inner) | Item::Box(inner) | Item::Align(_, inner, _) => {
                collect_words(inner, out);
            }
            Item::Layout(_, cells, _, _) => {
                for cell in cells {
                    collect_words(cell, out);
                }
            }
            Item::If(_, then, otherwise) => {
                collect_words(then, out);
                collect_words(otherwise, out);
            }
            _ => {}
        }
    }
}

/// The code of the warning at a template label that shows a field the
/// template shows nowhere as text (D-960-1), which `--strict-a11y` makes an
/// error.
pub const UNREAD_LABEL: &str = "template-label-unread";

/// The fields items show as text: `field(f)` and `slot(f)`, under any
/// condition.
fn text_fields(items: &[Item], out: &mut Vec<Name>) {
    for item in items {
        match item {
            Item::Field(name) | Item::Slot(name, _) => out.push(name.clone()),
            Item::Inline(_, inner) | Item::Box(inner) | Item::Align(_, inner, _) => {
                text_fields(inner, out)
            }
            Item::Layout(_, cells, _, _) => cells.iter().for_each(|c| text_fields(c, out)),
            Item::If(_, then, otherwise) => {
                text_fields(then, out);
                text_fields(otherwise, out);
            }
            _ => {}
        }
    }
}

/// The fields the labels of items' drawings show, each with its primitive.
fn label_fields(items: &[Item], out: &mut Vec<(Name, Span)>) {
    fn graphic(g: &Graphic, out: &mut Vec<(Name, Span)>) {
        if let Some(LabelSource::Field(name)) = &g.label {
            out.push((name.clone(), g.span));
        }
        for child in &g.children {
            graphic(child, out);
        }
    }
    for item in items {
        match item {
            Item::Graphic(g) => graphic(g, out),
            Item::Inline(_, inner) | Item::Box(inner) | Item::Align(_, inner, _) => {
                label_fields(inner, out)
            }
            Item::Layout(_, cells, _, _) => cells.iter().for_each(|c| label_fields(c, out)),
            Item::If(_, then, otherwise) => {
                label_fields(then, out);
                label_fields(otherwise, out);
            }
            _ => {}
        }
    }
}

/// Whether items show the element's number as text, `counter()`, under
/// any condition.
fn shows_number(items: &[Item]) -> bool {
    items.iter().any(|item| match item {
        Item::Counter => true,
        Item::Inline(_, inner) | Item::Box(inner) | Item::Align(_, inner, _) => shows_number(inner),
        Item::Layout(_, cells, _, _) => cells.iter().any(|c| shows_number(c)),
        Item::If(_, then, otherwise) => shows_number(then) || shows_number(otherwise),
        _ => false,
    })
}

/// The primitives whose labels show the element's number or marker.
fn label_numbers(items: &[Item], out: &mut Vec<Span>) {
    fn graphic(g: &Graphic, out: &mut Vec<Span>) {
        if matches!(g.label, Some(LabelSource::Number | LabelSource::Marker)) {
            out.push(g.span);
        }
        for child in &g.children {
            graphic(child, out);
        }
    }
    for item in items {
        match item {
            Item::Graphic(g) => graphic(g, out),
            Item::Inline(_, inner) | Item::Box(inner) | Item::Align(_, inner, _) => {
                label_numbers(inner, out)
            }
            Item::Layout(_, cells, _, _) => cells.iter().for_each(|c| label_numbers(c, out)),
            Item::If(_, then, otherwise) => {
                label_numbers(then, out);
                label_numbers(otherwise, out);
            }
            _ => {}
        }
    }
}

/// Whether items draw graphic primitives, which make a template's Office
/// class `Graphic` unless they are editable shapes (SPEC §5.3).
fn holds_graphic(items: &[Item]) -> bool {
    items.iter().any(|item| match item {
        Item::Graphic(_) => true,
        Item::Inline(_, inner) | Item::Box(inner) | Item::Align(_, inner, _) => {
            holds_graphic(inner)
        }
        Item::Layout(_, cells, _, _) => cells.iter().any(|c| holds_graphic(c)),
        Item::If(_, then, otherwise) => holds_graphic(then) || holds_graphic(otherwise),
        _ => false,
    })
}

/// Collects the fields items read, and raises the Office class to what
/// they use but graphic primitives ([`holds_graphic`]).
fn scan(items: &[Item], reads: &mut EcoVec<Name>, office: &mut OfficeClass) {
    for item in items {
        match item {
            Item::Field(name) => {
                if !reads.contains(name) {
                    reads.push(name.clone());
                }
            }
            Item::Inline(_, inner) | Item::Box(inner) | Item::Align(_, inner, _) => {
                scan(inner, reads, office);
            }
            Item::Layout(layout, cells, _, _) => {
                if *layout == Layout::Grid && cells.len() > 1 {
                    *office = (*office).max(OfficeClass::Grid);
                }
                for cell in cells {
                    scan(cell, reads, office);
                }
            }
            // Graphic primitives raise the class to `Graphic`
            // ([`holds_graphic`]) only where they are pictures.
            Item::Graphic(_) => {
                // The fields its labels show.
                let mut labels = Vec::new();
                label_fields(std::slice::from_ref(item), &mut labels);
                for (name, _) in labels {
                    if !reads.contains(&name) {
                        reads.push(name);
                    }
                }
            }
            Item::If(cond, then, otherwise) => {
                cond.reads(reads);
                scan(then, reads, office);
                scan(otherwise, reads, office);
            }
            Item::Text(_)
            | Item::Counter
            | Item::Term
            | Item::Word(..)
            | Item::Slot(..)
            | Item::Rule(..)
            | Item::Space(..)
            | Item::Image(..) => {}
        }
    }
}

/// A template expanded for an element: what the text stage collects in
/// place of the element's content (SPEC §5.3).
#[derive(Debug, Clone, Eq, PartialEq, Hash)]
pub struct Expansion {
    /// The template's name, or `None` for the element's default template.
    pub name: Option<Name>,
    /// The template's `render` block.
    pub span: Span,
    /// How the template exports to Office (SPEC §5.3), which the DOCX and
    /// PPTX writers read from the styled tree.
    pub office: OfficeClass,
    /// The header: a block of the part [`HEADER_PART`] before the body.
    pub header: Option<Arranged>,
    /// The body, in the element's own block; `None` where the template has
    /// no body, so the element's content is shown as it would be without
    /// one.
    pub body: Option<EcoVec<Piece>>,
    /// The content fields it places ([`Expansion::placed`]), worked out
    /// once.
    placed: Option<EcoVec<Name>>,
    /// Its backdrop, drawn in the element's border box behind its content
    /// (SPEC §5.3); `None` where the template has none, or none shows.
    pub backdrop: Option<Arc<Backdrop>>,
    /// What the display modes of its nodes withhold; `None` where they
    /// withhold nothing, as in most.
    pub withheld: Option<Arc<Withheld>>,
    /// The plain fields its nodes show.
    pub shown_fields: EcoVec<Name>,
}

/// What a template places of an element: a content field, whole or only
/// the instances of one element in it (`slot(s, element)`, D-478-1).
pub type Placement = (Name, Option<QualifiedName>);

/// What the display modes of a template's nodes withhold from an output
/// (SPEC §6.3, D-880-1).
#[derive(Debug, Clone, Default, Eq, PartialEq, Hash)]
pub struct Withheld {
    /// What nodes shown as a placeholder place, which no other node does,
    /// with the text that stands for it.
    pub replaced: EcoVec<(Placement, EcoString)>,
    /// What nodes in a line that ask for a space place, and placeholders
    /// inside a block that keeps one, which no later node does.
    pub held: EcoVec<Placement>,
    /// Whether a placeholder's text is shown.
    pub says: bool,
    /// The text of the plain fields in the nodes left out, a space or a
    /// placeholder in their place or not.
    pub text: EcoVec<EcoString>,
    /// The plain fields that only such nodes show.
    pub fields: EcoVec<Name>,
    /// The element's parts shown as a space, which a field in a line does
    /// not place ([`placements`]).
    pub kept: EcoVec<Name>,
    /// Nodes in a line, which has no block to keep, that ask for a space,
    /// and are left out: the name of each and the mode.
    pub spaceless: EcoVec<(EcoString, SpaceKind)>,
}

/// The space that `display: hidden` or `space` keeps of a block a template
/// makes (SPEC §6.3, D-880-1).
#[derive(Debug, Copy, Clone, Eq, PartialEq, Hash)]
pub struct NodeSpace {
    /// What keeps it.
    pub kind: SpaceKind,
    /// Its number among those of its expansion.
    pub index: u32,
}

impl NodeSpace {
    /// The location of the block in the instance at `element`: one of its
    /// own, by which layout and the Office writers find its space.
    pub fn location(self, element: folio_component::Location) -> folio_component::Location {
        folio_component::Location {
            source: element.source,
            instance: element.instance
                ^ 0x517c_c1b7_2722_0a95_u64.wrapping_mul(u64::from(self.index) + 1),
        }
    }
}

/// A template's backdrop expanded for an element (SPEC §5.3).
#[derive(Debug, Clone, Eq, PartialEq, Hash)]
pub struct Backdrop {
    /// Its primitives, in drawing order, a group's in its place.
    pub items: EcoVec<BackdropDrawn>,
}

/// A primitive of a backdrop, with its computed style.
#[derive(Debug, Clone, Eq, PartialEq, Hash)]
pub struct BackdropDrawn {
    /// The primitive: `shape`, `path` or `arrow`.
    pub name: Name,
    /// Its geometry in the border box, its lengths absolute.
    pub geometry: BoxGeometry<folio_component::Abs>,
    /// Its classes.
    pub classes: EcoVec<EcoString>,
    /// Its computed style.
    pub style: ComputedStyle,
    /// Its place among its siblings, which picks its palette colour.
    pub nth: usize,
    /// The primitive.
    pub span: Span,
}

impl Expansion {
    /// The content fields the expansion places: the body ([`BODY`]),
    /// slots and content fields that its `slot` and `field` pieces show.
    /// `None` where the template has no body, so the element's content is
    /// shown as it would be without one. Content it does not place is not
    /// shown (SPEC §5.3), and Select leaves it out, so that no later stage
    /// counts, numbers or labels it.
    pub fn placed(&self) -> Option<&[Name]> {
        self.placed.as_deref()
    }

    /// Works out [`Expansion::placed`].
    fn find_placed(&mut self) {
        fn walk(pieces: &[Piece], out: &mut EcoVec<Name>) {
            for piece in pieces {
                match piece {
                    Piece::Slot { name, .. } | Piece::Field { name, .. } => {
                        if !out.contains(name) {
                            out.push(name.clone());
                        }
                    }
                    Piece::Block(block) => walk(&block.children, out),
                    // A label shows a field's text, and places none of it.
                    Piece::Text { .. }
                    | Piece::Counter { .. }
                    | Piece::Image { .. }
                    | Piece::Drawing(_) => {}
                }
            }
        }
        let Some(body) = &self.body else {
            self.placed = None;
            return;
        };
        let mut out = EcoVec::new();
        if let Some(header) = &self.header {
            walk(&header.items, &mut out);
        }
        walk(body, &mut out);
        self.placed = Some(out);
    }

    /// The blocks whose space it keeps, outermost ones first; those inside
    /// another are not among them.
    pub fn spaces(&self) -> Vec<Block> {
        let mut out = Vec::new();
        if let Some(header) = &self.header {
            spaces_in(&header.items, &mut out);
        }
        spaces_in(self.body.as_deref().unwrap_or_default(), &mut out);
        out
    }

    /// What its nodes place outside every space.
    pub fn shown_placements(&self) -> Vec<Placement> {
        let kept = self.withheld.as_ref().map_or(&[][..], |w| &w.kept[..]);
        let mut out = Vec::new();
        if let Some(header) = &self.header {
            placements(&header.items, kept, &mut out);
        }
        placements(self.body.as_deref().unwrap_or_default(), kept, &mut out);
        out
    }

    /// The expansion with the blocks whose space it keeps empty: what the
    /// stages after Select read.
    pub fn emptied(&self) -> Self {
        fn empty(pieces: &mut EcoVec<Piece>) {
            for piece in pieces.make_mut() {
                if let Piece::Block(block) = piece {
                    match block.space {
                        Some(_) => block.children = EcoVec::new(),
                        None => empty(&mut block.children),
                    }
                }
            }
        }
        let mut out = self.clone();
        if let Some(header) = &mut out.header {
            empty(&mut header.items);
        }
        if let Some(body) = &mut out.body {
            empty(body);
        }
        out
    }
}

/// The blocks among pieces whose space is kept, but those inside another.
pub fn spaces_in(pieces: &[Piece], out: &mut Vec<Block>) {
    for piece in pieces {
        if let Piece::Block(block) = piece {
            match block.space {
                Some(_) => out.push(block.clone()),
                None => spaces_in(&block.children, out),
            }
        }
    }
}

/// What pieces place outside the blocks whose space is kept. A field in a
/// line places nothing of a part in `kept`, which is shown as a space: the
/// space stands where a slot places it.
pub fn placements(pieces: &[Piece], kept: &[Name], out: &mut Vec<Placement>) {
    for piece in pieces {
        match piece {
            Piece::Slot { name, only, .. } => out.push((name.clone(), only.clone())),
            Piece::Field { name, .. } if !kept.contains(name) => out.push((name.clone(), None)),
            Piece::Block(block) if block.space.is_none() => {
                placements(&block.children, kept, out);
            }
            _ => {}
        }
    }
}

/// What pieces place, those in blocks whose space is kept included.
fn all_placements(pieces: &[Piece], out: &mut Vec<Placement>) {
    for piece in pieces {
        match piece {
            Piece::Slot { name, only, .. } => out.push((name.clone(), only.clone())),
            Piece::Field { name, .. } => out.push((name.clone(), None)),
            Piece::Block(block) => all_placements(&block.children, out),
            _ => {}
        }
    }
}

/// Takes the labels that show a content field in `held` off the primitives
/// among pieces.
fn unlabel(pieces: &mut EcoVec<Piece>, held: &[Name]) {
    for piece in pieces.make_mut() {
        match piece {
            Piece::Block(block) => unlabel(&mut block.children, held),
            Piece::Drawing(drawing) => {
                let shows = |drawn: &Drawn| drawn.reads.as_ref().is_some_and(|n| held.contains(n));
                if drawing.items.iter().any(shows) {
                    for drawn in drawing.items.make_mut().iter_mut().filter(|d| shows(d)) {
                        drawn.label = None;
                    }
                }
            }
            _ => {}
        }
    }
}

/// A block of pieces in a style.
#[derive(Debug, Clone, Eq, PartialEq, Hash)]
pub struct Arranged {
    /// The block's computed style.
    pub style: ComputedStyle,
    /// What it holds, in order: for a header whose space is kept, the one
    /// block that keeps it, in the header's style, so that the header is
    /// still the element's to the Office writers.
    pub items: EcoVec<Piece>,
}

impl Arranged {
    /// The header as a block of its own.
    pub fn block(&self) -> Block {
        Block {
            kind: BlockKind::Header,
            style: self.style.clone(),
            children: self.items.clone(),
            space: None,
        }
    }
}

/// A piece of an expanded template. Text, numbers, inline fields and
/// images run together into paragraphs; the other pieces are blocks.
#[derive(Debug, Clone, Eq, PartialEq, Hash)]
pub enum Piece {
    /// Text in a style.
    Text {
        /// The text.
        text: EcoString,
        /// Its style.
        style: ComputedStyle,
    },
    /// The element's number, which the Resolve stage gives.
    Counter {
        /// Its style.
        style: ComputedStyle,
    },
    /// The content of a content field, inline, in a style.
    Field {
        /// The field.
        name: Name,
        /// The style of its text.
        style: ComputedStyle,
    },
    /// The content of the body ([`BODY`]), a slot or a content field, as
    /// blocks, in the style of its part; in a line, as an inline element's
    /// template places it, in the style of the primitives around it.
    Slot {
        /// The slot.
        name: Name,
        /// The style of the primitives around it.
        style: ComputedStyle,
        /// With `slot(s, element)`, the element whose instances in the slot
        /// it places, and only those (D-478-1).
        only: Option<QualifiedName>,
        /// The elements whose instances in the slot another
        /// `slot(s, element)` of the template places, which this one
        /// leaves out.
        except: EcoVec<QualifiedName>,
    },
    /// An image of the project.
    Image {
        /// Its path in the project.
        path: EcoString,
        /// Its width: `auto`, a length, or a ratio of its lines.
        width: folio_component::Value,
        /// Its description, which PDF/UA-1 asks for (SPEC §11.1).
        alt: Option<EcoString>,
        /// Its style.
        style: ComputedStyle,
        /// The primitive.
        span: Span,
    },
    /// Graphic primitives drawn together, as one drawing in the line
    /// (SPEC §5.3, §9.1).
    Drawing(Drawing),
    /// A block.
    Block(Block),
}

/// The graphic primitives a template draws together: those that stand
/// next to each other with one unit (D-887-2), on a coordinate system
/// whose `y` grows upwards, laid out as one object of the line whose
/// lowest point stands on its baseline, as a drawing in content does
/// (D-887-3).
#[derive(Debug, Clone, Eq, PartialEq, Hash)]
pub struct Drawing {
    /// Its primitives, in order, a group's in its place.
    pub items: EcoVec<Drawn>,
    /// The length of a unit: `unit:`, or 1em of the text it stands in
    /// (D-887-1).
    pub unit: folio_component::Abs,
    /// How many primitives stand in it outside groups: the place the next
    /// takes among its siblings, which picks its palette colour.
    pub top: usize,
    /// The style of the text it stands in.
    pub style: ComputedStyle,
    /// Its first primitive.
    pub span: Span,
    /// Whether Office files get it as editable shapes: its element's
    /// `export-as: native` (SPEC §9.4).
    pub native: bool,
}

/// A graphic primitive of a template's drawing.
#[derive(Debug, Clone, Eq, PartialEq, Hash)]
pub struct Drawn {
    /// The primitive: `shape`, `path`, `arrow`, `axis` or `label`.
    pub name: Name,
    /// Its label: its text, and the style of its part `label` (a `label`
    /// primitive's text is its body, in its own style). A field's value is
    /// its text: a content field's plain text, so that the label, which is
    /// decoration, places none of its content (D-960-1). The element's
    /// number or marker is resolved after styling (D-1644-1).
    pub label: Option<(LabelText, ComputedStyle)>,
    /// The content field whose text the label shows.
    pub reads: Option<Name>,
    /// Its fields, as content's call of it would give them.
    pub fields: eval::Dict,
    /// Its computed style.
    pub style: ComputedStyle,
    /// Its place among its siblings, which picks its palette colour.
    pub nth: usize,
    /// The primitive.
    pub span: Span,
}

/// A block a template makes.
#[derive(Debug, Clone, Eq, PartialEq, Hash)]
pub struct Block {
    /// What kind of block.
    pub kind: BlockKind,
    /// Its computed style.
    pub style: ComputedStyle,
    /// What it holds.
    pub children: EcoVec<Piece>,
    /// The space `hidden` or `space` keeps in its place: Select measures
    /// what it holds and leaves it empty ([`Expansion::emptied`]).
    pub space: Option<NodeSpace>,
}

/// What a block of a template is.
#[derive(Debug, Copy, Clone, Eq, PartialEq, Hash)]
pub enum BlockKind {
    /// The header ([`Arranged::block`]).
    Header,
    /// A row: a grid of one row, whose blocks are its cells.
    Row,
    /// A grid, whose blocks are its cells.
    Grid,
    /// A cell of a row or grid.
    Cell,
    /// A block of a stack, or a box.
    Box,
    /// A rule.
    Rule,
    /// An empty block of a height.
    Space,
    /// A trailer below its element's content (`trailer-position: below`,
    /// SPEC §5.1).
    Trailer,
}

/// What [`expand`] makes.
#[derive(Debug, Copy, Clone, Eq, PartialEq)]
pub(super) enum Expands {
    /// A render template.
    Template,
    /// A trailer in a line, whose pieces stand in it as an inline
    /// element's do.
    Trailer,
    /// A trailer below its element's content (`trailer-position: below`),
    /// in a block of its own.
    Below,
}

impl BlockKind {
    /// The part name the text stage gives the block.
    pub fn part(self) -> &'static str {
        match self {
            Self::Header => HEADER_PART,
            Self::Row => "row",
            Self::Grid => "grid",
            Self::Cell => "cell",
            Self::Box => "box",
            Self::Rule => "rule",
            Self::Space => "space",
            Self::Trailer => TRAILER_PART,
        }
    }

    /// Whether the block is a grid, whose blocks are its cells.
    pub fn is_grid(self) -> bool {
        matches!(self, Self::Row | Self::Grid)
    }
}

/// What expanding a template needs of the style stage: the styles of the
/// nodes it makes.
pub(super) trait Restyle {
    /// Where a node is matched: the views of its ancestors.
    type Cx: Copy;

    /// The style of a node the template makes, named `name`, under `parent`
    /// in context `cx`, with `extra` declarations of the primitive above
    /// every rule; and the context of its own children.
    fn restyle(
        &mut self,
        name: NodeName,
        cx: Self::Cx,
        parent: &ComputedStyle,
        extra: EcoVec<Decl>,
    ) -> (ComputedStyle, Self::Cx);

    /// The style of a node the template makes, as [`Self::restyle`] gives
    /// it, with `classes`: a graphic primitive's (SPEC §9.2).
    fn restyle_classed(
        &mut self,
        name: NodeName,
        classes: EcoVec<EcoString>,
        cx: Self::Cx,
        parent: &ComputedStyle,
        extra: EcoVec<Decl>,
    ) -> (ComputedStyle, Self::Cx);

    /// The style of a cell of a template's grid, at `place`
    /// (for `:nth-col(n)` and `:nth-row(n)`; the default for none), after the
    /// cells at `prev` (in order, the nearest last, for `+`), under
    /// `parent` in context `cx`; and the context of its own children.
    fn restyle_cell(
        &mut self,
        cx: Self::Cx,
        parent: &ComputedStyle,
        place: CellPlace,
        prev: &[CellPlace],
    ) -> (ComputedStyle, Self::Cx);

    /// The style of a node no rule matches, such as a cell of a row, under
    /// `parent` with `extra` declarations.
    fn plain(&mut self, parent: &ComputedStyle, extra: EcoVec<Decl>) -> ComputedStyle;

    /// The reference word of an element in the language of a style.
    fn term(&mut self, element: &QualifiedName, style: &ComputedStyle) -> Option<EcoString>;

    /// The word for `key` in the language of a style: the one the
    /// component of `element` gives, else the core's (SPEC §4.5).
    fn word(
        &mut self,
        element: &QualifiedName,
        key: &Name,
        style: &ComputedStyle,
    ) -> Option<EcoString>;

    /// The properties.
    fn props(&self) -> &Properties;
}

/// Whether a style computes `display: none`.
pub(super) fn displays_none(style: &ComputedStyle, props: &Properties) -> bool {
    match style.value(props, props.builtin("display")) {
        Some(folio_component::Value::None) => true,
        Some(folio_component::Value::Keyword(k)) => k.as_str() == "none",
        _ => false,
    }
}

/// How a node a template makes is shown (SPEC §6.3).
enum Mode {
    /// As it is.
    Shown,
    /// Left out.
    None,
    /// Its content left out, its space kept.
    Space(SpaceKind),
    /// Its content replaced by a text.
    Placeholder(EcoString),
}

/// How the display mode of a style shows a node a template makes, as Select
/// reads that of an element's part.
fn mode(style: &ComputedStyle, props: &Properties) -> Mode {
    use folio_component::Value as V;
    let display = style.value(props, props.builtin("display"));
    match display {
        Some(V::None) => Mode::None,
        Some(V::Keyword(k)) if k.as_str() == "none" => Mode::None,
        Some(V::Keyword(k)) if k.as_str() == "hidden" => Mode::Space(SpaceKind::Hidden),
        Some(V::Call(name, args)) if name.as_str() == "placeholder" => match &args[..] {
            [V::Str(text)] => Mode::Placeholder(text.clone()),
            // The declaration was reported.
            _ => Mode::None,
        },
        // No state shows a part that `visibility: hidden` hides.
        _ if super::is_invisible(style, props, props.builtin("visibility")) => {
            Mode::Space(SpaceKind::Hidden)
        }
        Some(V::Keyword(k)) if k.as_str() == "space" => Mode::Space(SpaceKind::Sized),
        _ => Mode::Shown,
    }
}

/// Whether a style's display mode shows what it styles, which `none`,
/// `hidden`, `space` and a placeholder do not.
pub(crate) fn is_shown(style: &ComputedStyle, props: &Properties) -> bool {
    matches!(mode(style, props), Mode::Shown)
}

/// Whether a piece holds nothing: a block, other than a rule or a space,
/// whose children all hold nothing.
fn holds_nothing(piece: &Piece) -> bool {
    match piece {
        Piece::Block(block) => {
            block.space.is_none()
                && !matches!(block.kind, BlockKind::Rule | BlockKind::Space)
                && block.children.iter().all(holds_nothing)
        }
        _ => false,
    }
}

/// The fields of an element that a template reads, with their values: a
/// key of the template's expansion.
pub(super) fn read_fields(template: &Template, fields: &Fields<'_>) -> EcoVec<eval::Value> {
    template
        .reads
        .iter()
        .flat_map(|name| {
            [
                fields.get(name).cloned().unwrap_or(eval::Value::None),
                eval::Value::Bool(fields.spaces.contains(name)),
            ]
        })
        .collect()
}

/// Expands a template for an element whose style is `style` and whose
/// context, as its parts see it, is `cx`; or the items of its trailer,
/// styled below the part `trailer`.
pub(super) fn expand<R: Restyle>(
    restyle: &mut R,
    template: &Template,
    element: &Fields<'_>,
    style: &ComputedStyle,
    cx: R::Cx,
    expands: Expands,
) -> Expansion {
    // Its graphic primitives as editable shapes, its text staying text,
    // with `export-as: native` on the element (SPEC §5.3, §9.4).
    let native = matches!(
        style.value(restyle.props(), restyle.props().builtin("export-as")),
        Some(folio_component::Value::Keyword(k)) if k.as_str() == "native"
    );
    // The template of a note is set in blocks, in the margin.
    let in_line = expands != Expands::Template || element.element.kind == ElementKind::Inline;
    let mut ex = Expander::new(restyle, element, in_line, native);
    let header = template.header.as_ref().map(|items| {
        let part = NodeName::Part(Name::new(HEADER_PART).expect("an identifier"));
        let outer = style;
        let (style, cx) = ex.restyle.restyle(part, cx, style, EcoVec::new());
        // A header that `display: none` hides, or whose items hiding
        // leaves with nothing, holds nothing.
        let before = ex.hidden;
        let nothing = |style| Arranged {
            items: EcoVec::new(),
            style,
        };
        let Some(space) = ex.opens(HEADER_PART, &style) else {
            ex.leaves_out(items, &style);
            return nothing(style);
        };
        let at = At {
            cx,
            block: style.clone(),
            inline: style.clone(),
        };
        let items = ex.items(items, &at);
        ex.closes(space);
        if ex.empties(before, space, &items) {
            return nothing(style);
        }
        match space {
            None => Arranged { items, style },
            Some(_) => Arranged {
                style: ex.restyle.plain(outer, EcoVec::new()),
                items: EcoVec::from([Piece::Block(Block {
                    kind: BlockKind::Header,
                    style,
                    children: items,
                    space,
                })]),
            },
        }
    });
    let body = template.body.as_ref().map(|items| {
        if expands != Expands::Template {
            return ex.trailer(items, cx, style, expands == Expands::Below);
        }
        let at = At {
            cx,
            block: style.clone(),
            inline: style.clone(),
        };
        ex.items(items, &at)
    });
    // The backdrop, styled below the part `backdrop` (SPEC §5.3).
    let backdrop = template.backdrop.as_ref().and_then(|items| {
        let part = NodeName::Part(Name::new(BACKDROP_PART).expect("an identifier"));
        let (style, cx) = ex.restyle.restyle(part, cx, style, EcoVec::new());
        // It stands behind the block and takes no space of its own.
        if !matches!(mode(&style, ex.restyle.props()), Mode::Shown) {
            return None;
        }
        let mut out = EcoVec::new();
        ex.box_items(items, cx, &style, &mut 0, &mut out);
        (!out.is_empty()).then(|| Arc::new(Backdrop { items: out }))
    });
    let placeholders = std::mem::take(&mut ex.placeholders);
    let mut withheld = std::mem::take(&mut ex.withheld);
    let shown_fields = EcoVec::from(std::mem::take(&mut ex.shown_fields));
    withheld.fields.retain(|name| !shown_fields.contains(name));
    let mut expansion = trim(Expansion {
        name: template.name.clone(),
        span: template.span,
        office: match native {
            true => template.office_native,
            false => template.office,
        },
        header,
        body,
        placed: None,
        backdrop,
        withheld: None,
        shown_fields,
    });
    fill_except(&mut expansion);
    // The rule that hides a part `header`, as an entry's of a collection
    // is named, hides the template's header too, which keeps the space of
    // both where it shows that part.
    let own = expansion.header.as_ref().is_some_and(|header| {
        let mut all = Vec::new();
        all_placements(&header.items, &mut all);
        matches!(&header.items[..], [Piece::Block(block)] if block.space.is_some())
            && all.iter().any(|(name, _)| name.as_str() == HEADER_PART)
    });
    let kept: EcoVec<Name> = element
        .spaces
        .iter()
        .filter(|name| !own || name.as_str() != HEADER_PART)
        .cloned()
        .collect();
    withhold(&mut expansion, &placeholders, &kept, &mut withheld);
    if withheld != Withheld::default() || !expansion.spaces().is_empty() {
        withheld.kept = kept;
        expansion.withheld = Some(Arc::new(withheld));
    }
    expansion.find_placed();
    expansion
}

/// A backdrop's geometry with its lengths in `em` and `rem` made absolute
/// at the font sizes `sizes`.
pub(super) fn absolute(
    geometry: &BoxGeometry<eval::Length>,
    sizes: super::Sizes,
) -> BoxGeometry<folio_component::Abs> {
    let len = |l: &BoxLen<eval::Length>| BoxLen {
        ratio: l.ratio,
        length: l.length.at(sizes.font, sizes.root),
    };
    let point = |(x, y): &BoxPoint<eval::Length>| (len(x), len(y));
    let points = |ps: &EcoVec<BoxPoint<eval::Length>>| ps.iter().map(point).collect();
    match geometry {
        BoxGeometry::Rect(a, b) => BoxGeometry::Rect(point(a), point(b)),
        BoxGeometry::RoundedRect(a, b, r) => BoxGeometry::RoundedRect(point(a), point(b), len(r)),
        BoxGeometry::Circle(c, r) => BoxGeometry::Circle(point(c), len(r)),
        BoxGeometry::Ellipse(c, rx, ry) => BoxGeometry::Ellipse(point(c), len(rx), len(ry)),
        BoxGeometry::Polygon(ps) => BoxGeometry::Polygon(points(ps)),
        BoxGeometry::Polyline(ps) => BoxGeometry::Polyline(points(ps)),
        BoxGeometry::Path {
            points: ps,
            closed,
            smooth,
        } => BoxGeometry::Path {
            points: points(ps),
            closed: *closed,
            smooth: *smooth,
        },
        BoxGeometry::Arrow(ps) => BoxGeometry::Arrow(points(ps)),
        BoxGeometry::Label(at) => BoxGeometry::Label(point(at)),
        BoxGeometry::Grid => BoxGeometry::Grid,
        BoxGeometry::Group => BoxGeometry::Group,
    }
}

/// An expansion whose header holds nothing, as when its conditions all
/// fail, has no header block.
fn trim(mut expansion: Expansion) -> Expansion {
    if expansion
        .header
        .as_ref()
        .is_some_and(|h| h.items.is_empty())
    {
        expansion.header = None;
    }
    expansion
}

/// Settles what the display modes of an expansion's nodes withhold
/// (D-880-1). What a node shown as a space or a placeholder places is
/// placed there, as content placed twice is shown where it is first placed,
/// so no node after it shows it. The nodes numbered in `placeholders` then
/// hold their text alone. `kept` are the parts shown as a space, which a
/// field in a line does not place.
fn withhold(
    expansion: &mut Expansion,
    placeholders: &[(u32, EcoString)],
    kept: &[Name],
    withheld: &mut Withheld,
) {
    struct Walk<'a> {
        kept: &'a [Name],
        /// What is placed so far, and whether a space or a placeholder
        /// holds it.
        placed: Vec<(Placement, bool)>,
    }
    impl Walk<'_> {
        fn pieces(&mut self, pieces: &mut EcoVec<Piece>, held: bool) {
            let mut out = EcoVec::with_capacity(pieces.len());
            for mut piece in std::mem::take(pieces) {
                let placement = match &mut piece {
                    Piece::Slot { name, only, .. } => Some((name.clone(), only.clone())),
                    // It places nothing: the part's own space stands
                    // elsewhere.
                    Piece::Field { name, .. } if held && self.kept.contains(name) => continue,
                    Piece::Field { name, .. } if !self.kept.contains(name) => {
                        Some((name.clone(), None))
                    }
                    Piece::Block(block) => {
                        let held = held || block.space.is_some();
                        self.pieces(&mut block.children, held);
                        None
                    }
                    _ => None,
                };
                if let Some(placement) = placement {
                    match self.placed.iter().find(|(p, _)| *p == placement) {
                        Some((_, before)) if *before || held => continue,
                        Some(_) => {}
                        None => self.placed.push((placement, held)),
                    }
                }
                out.push(piece);
            }
            *pieces = out;
        }
    }
    /// The text that replaces what the block of `space` holds, with what
    /// the block places noted in `replaced`.
    fn text(
        space: Option<NodeSpace>,
        holds: &[Piece],
        placeholders: &[(u32, EcoString)],
        replaced: &mut EcoVec<(Placement, EcoString)>,
    ) -> Option<EcoString> {
        let index = space?.index;
        let (_, text) = placeholders.iter().find(|(i, _)| *i == index)?;
        let mut places = Vec::new();
        all_placements(holds, &mut places);
        replaced.extend(places.into_iter().map(|p| (p, text.clone())));
        Some(text.clone())
    }
    /// Puts the text of each placeholder in place of what its block holds.
    fn replace(
        pieces: &mut EcoVec<Piece>,
        placeholders: &[(u32, EcoString)],
        replaced: &mut EcoVec<(Placement, EcoString)>,
        held: &mut EcoVec<Placement>,
    ) {
        for piece in pieces.make_mut() {
            let Piece::Block(block) = piece else {
                continue;
            };
            let Some(text) = text(block.space, &block.children, placeholders, replaced) else {
                let before = replaced.len();
                replace(&mut block.children, placeholders, replaced, held);
                // A text inside a block whose space is kept is not shown.
                if block.space.is_some() {
                    held.extend(replaced.iter().skip(before).map(|(p, _)| p.clone()));
                    replaced.truncate(before);
                }
                continue;
            };
            block.space = None;
            block.children = EcoVec::from([Piece::Text {
                text,
                style: block.style.clone(),
            }]);
            if !matches!(
                block.kind,
                BlockKind::Cell | BlockKind::Header | BlockKind::Trailer
            ) {
                // A text is no row of cells, and no rule.
                block.kind = BlockKind::Box;
            }
        }
    }

    let mut walk = Walk {
        kept,
        placed: Vec::new(),
    };
    if let Some(header) = &mut expansion.header {
        walk.pieces(&mut header.items, false);
    }
    if let Some(body) = &mut expansion.body {
        walk.pieces(body, false);
    }
    // A label shows the text of a content field, and so none of one that a
    // node holds.
    let held: Vec<Name> = walk
        .placed
        .into_iter()
        .filter_map(|(placement, held)| held.then_some(placement))
        .chain(withheld.held.iter().cloned())
        .chain(withheld.replaced.iter().map(|(p, _)| p.clone()))
        .map(|(name, _)| name)
        .collect();
    if !held.is_empty() {
        let header = expansion.header.as_mut().map(|h| &mut h.items);
        for pieces in header.into_iter().chain(&mut expansion.body) {
            unlabel(pieces, &held);
        }
    }
    if placeholders.is_empty() {
        return;
    }
    withheld.says = true;
    let Withheld { replaced, held, .. } = withheld;
    if let Some(header) = &mut expansion.header {
        replace(&mut header.items, placeholders, replaced, held);
        // A header that shows a text is the header itself.
        if let [Piece::Block(block)] = &header.items[..]
            && block.kind == BlockKind::Header
            && block.space.is_none()
        {
            *header = Arranged {
                style: block.style.clone(),
                items: block.children.clone(),
            };
        }
    }
    if let Some(body) = &mut expansion.body {
        replace(body, placeholders, replaced, held);
    }
}

struct Expander<'r, 'e, R: Restyle> {
    restyle: &'r mut R,
    element: &'e Fields<'e>,
    name: &'e QualifiedName,
    /// A count that goes up whenever `display: none` hides a node, so
    /// that a block can tell whether hiding removed something from it: a
    /// block hiding leaves with nothing is left out, one empty for other
    /// reasons alone (an unset field) is kept.
    hidden: usize,
    /// Whether an item other than a graphic primitive stood since the last
    /// one, so that the next starts a drawing of its own (D-887-2), even
    /// where the item showed nothing, as a field that is not set.
    seam: bool,
    /// Whether the element's drawings go to Office files as editable
    /// shapes (`export-as: native`).
    native: bool,
    /// Whether what the template makes stands in a line, where no block
    /// keeps a space.
    in_line: bool,
    /// How many spaces it keeps so far, those of placeholders included.
    spaces: u32,
    /// The text of each node shown as a placeholder, by the number of the
    /// space that holds its place until [`withhold`].
    placeholders: Vec<(u32, EcoString)>,
    /// What the nodes withhold, so far.
    withheld: Withheld,
    /// How many of the nodes open are shown as a space or a placeholder.
    holding: usize,
    /// The plain fields shown outside those.
    shown_fields: Vec<Name>,
    /// What the nodes place so far.
    placed: Vec<Placement>,
}

/// Where items are expanded: the context of their nodes, the style of the
/// block they are in, and the style of their text.
struct At<C> {
    cx: C,
    block: ComputedStyle,
    inline: ComputedStyle,
}

impl<C: Copy> At<C> {
    fn with(&self, cx: C, style: &ComputedStyle) -> Self {
        Self {
            cx,
            block: style.clone(),
            inline: style.clone(),
        }
    }
}

impl<'r, 'e, R: Restyle> Expander<'r, 'e, R> {
    /// An expander for `element`, in a line or not, its drawings editable
    /// shapes in Office files where `native`.
    fn new(restyle: &'r mut R, element: &'e Fields<'e>, in_line: bool, native: bool) -> Self {
        Self {
            restyle,
            element,
            name: &element.element.name,
            in_line,
            hidden: 0,
            spaces: 0,
            placeholders: Vec::new(),
            withheld: Withheld::default(),
            holding: 0,
            shown_fields: Vec::new(),
            placed: Vec::new(),
            seam: true,
            native,
        }
    }

    /// The text of a field of the element, with the quotation marks of the
    /// language of `style`.
    fn shown_text(
        &self,
        field: &Name,
        content: &eval::Content,
        style: &ComputedStyle,
    ) -> EcoString {
        let props = self.restyle.props();
        let lang = match style.value(props, props.builtin("lang")) {
            Some(folio_component::Value::Str(tag)) => folio_text::Lang::new(tag),
            _ => None,
        };
        let quotes = lang.unwrap_or_else(folio_text::Lang::english).quotes();
        let at = super::TextPlace::new(self.element.element.location, field.as_str());
        content.shown_text(&super::Languages::one(quotes), &at)
    }

    /// Whether the field `name` is one the document says of itself
    /// (D-2053-1).
    fn is_doc_own(&self, name: &Name) -> bool {
        crate::model::is_doc_own_field(self.name, name.as_str())
    }

    /// A field the document says of itself as text on one line, an array's
    /// items joined by commas, as furniture prints it (D-2053-1).
    fn own_text(&self, field: &Name, value: &eval::Value, style: &ComputedStyle) -> EcoString {
        match value {
            eval::Value::None => EcoString::new(),
            eval::Value::Content(content) => {
                let text = self.shown_text(field, content, style);
                let words: Vec<&str> = text.split_whitespace().collect();
                words.join(" ").into()
            }
            eval::Value::Array(items) => {
                let items: Vec<EcoString> = items
                    .iter()
                    .map(|item| self.own_text(field, item, style))
                    .filter(|text| !text.is_empty())
                    .collect();
                items.join(", ").into()
            }
            eval::Value::Str(text) => text.clone(),
            other => other.repr(),
        }
    }

    fn items(&mut self, items: &[Item], at: &At<R::Cx>) -> EcoVec<Piece> {
        let mut out = EcoVec::new();
        for item in items {
            self.item(item, at, &mut out);
        }
        out
    }

    fn item(&mut self, item: &Item, at: &At<R::Cx>, out: &mut EcoVec<Piece>) {
        if !matches!(item, Item::Graphic(_) | Item::If(..)) {
            self.seam = true;
        }
        match item {
            Item::Text(text) => out.push(Piece::Text {
                text: text.clone(),
                style: at.inline.clone(),
            }),
            Item::Field(name) => match self.element.get(name) {
                None | Some(eval::Value::None) => {}
                Some(eval::Value::Content(content)) if content.is_empty() => {}
                // Content that a dynamic element's fallback shows.
                Some(eval::Value::Array(items)) if items.is_empty() => {}
                // What the document says of itself, as furniture prints it
                // (D-2053-1): text, which is no part of the document.
                Some(value) if self.is_doc_own(name) => {
                    let text = self.own_text(name, value, &at.inline);
                    if !text.trim().is_empty() {
                        out.push(Piece::Text {
                            text,
                            style: at.inline.clone(),
                        });
                    }
                }
                Some(eval::Value::Content(_)) => {
                    if self.element.spaces.contains(name) || self.places((name.clone(), None)) {
                        out.push(Piece::Field {
                            name: name.clone(),
                            style: at.inline.clone(),
                        });
                    }
                }
                Some(value) => {
                    let text = match value {
                        eval::Value::Str(s) => s.clone(),
                        other => other.repr(),
                    };
                    self.shows_field(name);
                    out.push(Piece::Text {
                        text,
                        style: at.inline.clone(),
                    });
                }
            },
            Item::Counter => out.push(Piece::Counter {
                style: at.inline.clone(),
            }),
            Item::Term => {
                if let Some(text) = self.restyle.term(self.name, &at.inline) {
                    out.push(Piece::Text {
                        text,
                        style: at.inline.clone(),
                    });
                }
            }
            Item::Word(key, _) => {
                if let Some(text) = self.restyle.word(self.name, key, &at.inline) {
                    out.push(Piece::Text {
                        text,
                        style: at.inline.clone(),
                    });
                }
            }
            // What a plain slot leaves out is known once the expansion is:
            // [`fill_except`].
            Item::Slot(name, only) => {
                if self.places((name.clone(), only.clone())) {
                    out.push(Piece::Slot {
                        name: name.clone(),
                        style: at.inline.clone(),
                        only: only.clone(),
                        except: EcoVec::new(),
                    });
                }
            }
            Item::Inline(kind, items) => {
                let name = match kind {
                    Inline::Strong => element_name("strong"),
                    Inline::Emph => element_name("emph"),
                    Inline::Badge => part_name("badge"),
                };
                let part = match kind {
                    Inline::Strong => "strong",
                    Inline::Emph => "emph",
                    Inline::Badge => "badge",
                };
                let (style, cx) = self.restyle.restyle(name, at.cx, &at.inline, EcoVec::new());
                if self.hides(part, &style) {
                    self.leaves_out(items, &style);
                    return;
                }
                if let Mode::Placeholder(text) = mode(&style, self.restyle.props()) {
                    self.leaves_out(items, &style);
                    out.push(Piece::Text { text, style });
                    return;
                }
                let inner = At {
                    cx,
                    block: at.block.clone(),
                    inline: style,
                };
                for item in items.iter() {
                    self.item(item, &inner, out);
                }
            }
            Item::Layout(layout, cells, columns, span) => {
                if let Some(block) = self.layout(*layout, cells, columns, *span, at) {
                    out.push(Piece::Block(block));
                }
            }
            Item::Box(items) => {
                let (style, cx) =
                    self.restyle
                        .restyle(part_name("box"), at.cx, &at.block, EcoVec::new());
                let Some(space) = self.opens("box", &style) else {
                    self.leaves_out(items, &style);
                    return;
                };
                let before = self.hidden;
                let children = self.items(items, &at.with(cx, &style));
                self.closes(space);
                if self.empties(before, space, &children) {
                    return;
                }
                out.push(Piece::Block(Block {
                    kind: BlockKind::Box,
                    style,
                    children,
                    space,
                }));
            }
            Item::Align(align, items, span) => {
                let extra = self.decls(&[("align", Declared::Keyword(name(align)))], *span);
                let style = self.restyle.plain(&at.block, extra);
                let before = self.hidden;
                let children = self.items(items, &at.with(at.cx, &style));
                if self.hidden > before && children.iter().all(holds_nothing) {
                    return;
                }
                out.push(Piece::Block(Block {
                    kind: BlockKind::Box,
                    style,
                    children,
                    space: None,
                }));
            }
            Item::Rule(stroke, span) => {
                let extra = match stroke {
                    Some(stroke) => self.decls(&[("border-top", stroke.clone())], *span),
                    None => EcoVec::new(),
                };
                let (style, _) = self
                    .restyle
                    .restyle(part_name("rule"), at.cx, &at.block, extra);
                let Some(space) = self.opens("rule", &style) else {
                    return;
                };
                self.closes(space);
                out.push(Piece::Block(Block {
                    kind: BlockKind::Rule,
                    style,
                    children: EcoVec::new(),
                    space,
                }));
            }
            Item::Space(length, span) => {
                let extra = self.decls(&[("min-height", length.clone())], *span);
                let style = self.restyle.plain(&at.block, extra);
                out.push(Piece::Block(Block {
                    kind: BlockKind::Space,
                    style,
                    children: EcoVec::new(),
                    space: None,
                }));
            }
            Item::Image(path, width, alt, span) => {
                let width = width
                    .as_ref()
                    .and_then(|w| super::value::compute_sized(w, self.sizes(&at.inline)).ok())
                    .unwrap_or(folio_component::Value::Auto);
                out.push(Piece::Image {
                    path: path.clone(),
                    width,
                    alt: alt.clone(),
                    style: at.inline.clone(),
                    span: *span,
                });
            }
            Item::Graphic(graphic) => self.drawing(graphic, at, out),
            Item::If(cond, then, otherwise) => {
                let shown = if truthy(&cond.eval(self.element)) {
                    then
                } else {
                    otherwise
                };
                for item in shown.iter() {
                    self.item(item, at, out);
                }
            }
        }
    }

    /// A graphic primitive, drawn with those next to it that have its unit
    /// (D-887-2): text, a field or a block between them starts a new
    /// drawing.
    fn drawing(&mut self, graphic: &Graphic, at: &At<R::Cx>, out: &mut EcoVec<Piece>) {
        let size = self.font_size(&at.inline);
        let root = at.inline.root_size();
        let unit = graphic.unit.map_or(size, |length| length.at(size, root));
        let joins =
            !self.seam && matches!(out.last(), Some(Piece::Drawing(last)) if last.unit == unit);
        let nth = match out.last() {
            Some(Piece::Drawing(last)) if joins => last.top,
            _ => 0,
        };
        let mut items = EcoVec::new();
        // A group whose primitives are all hidden draws nothing either.
        if !self.drawn(graphic, at.cx, &at.inline, nth, &mut items) || items.is_empty() {
            return;
        }
        self.seam = false;
        if joins && let Some(Piece::Drawing(last)) = out.make_mut().last_mut() {
            last.items.extend(items);
            last.top += 1;
            return;
        }
        out.push(Piece::Drawing(Drawing {
            items,
            unit,
            top: 1,
            style: at.inline.clone(),
            span: graphic.span,
            native: self.native,
        }));
    }

    /// A primitive styled as content's is, by its name and classes under
    /// `parent`, and the primitives a group holds under the group; `false`
    /// when `display: none` hides it.
    fn drawn(
        &mut self,
        graphic: &Graphic,
        cx: R::Cx,
        parent: &ComputedStyle,
        nth: usize,
        out: &mut EcoVec<Drawn>,
    ) -> bool {
        let name = NodeName::Element(QualifiedName::unqualified(graphic.name.clone()));
        let (style, cx) =
            self.restyle
                .restyle_classed(name, graphic.classes.clone(), cx, parent, EcoVec::new());
        // A primitive has no block, nor text to replace.
        if self.hides(graphic.name.as_str(), &style) {
            self.discards_graphic(graphic);
            return false;
        }
        if matches!(mode(&style, self.restyle.props()), Mode::Placeholder(_)) {
            self.hidden += 1;
            self.discards_graphic(graphic);
            return false;
        }
        if graphic.name.as_str() == "group" {
            for (i, child) in graphic.children.iter().enumerate() {
                self.drawn(child, cx, &style, i, out);
            }
            return true;
        }
        // A label in the style of the primitive's part `label`, as
        // content's labels are (SPEC §9.3); a `label` primitive's text in
        // its own.
        let text = graphic.label.as_ref().and_then(|source| match source {
            LabelSource::Text(text) => Some(LabelText::Text(text.clone())),
            LabelSource::Field(name) => match self.element.get(name)? {
                eval::Value::None => None,
                // Content that a dynamic element's fallback shows.
                eval::Value::Array(items) if items.is_empty() => None,
                own if self.is_doc_own(name) => Some(self.own_text(name, own, &style))
                    .filter(|t| !t.is_empty())
                    .map(LabelText::Text),
                eval::Value::Content(content) => Some(self.shown_text(name, content, &style))
                    .filter(|t| !t.trim().is_empty())
                    .map(LabelText::Text),
                eval::Value::Str(s) => Some(LabelText::Text(s.clone())),
                other => Some(LabelText::Text(other.repr())),
            },
            LabelSource::Number => Some(LabelText::Number),
            LabelSource::Marker => Some(LabelText::Marker),
        });
        let label = match text {
            Some(text) if graphic.name.as_str() == "label" => Some((text, style.clone())),
            Some(text) => {
                // Matched by the name `label`, which a selector resolves to
                // the built-in element: `example shape label { .. }`.
                let part = NodeName::Element(QualifiedName::unqualified(
                    Name::new("label").expect("an identifier"),
                ));
                let (part_style, _) =
                    self.restyle
                        .restyle_classed(part, EcoVec::new(), cx, &style, EcoVec::new());
                // A label that a display mode hides draws nothing: it takes
                // no space.
                matches!(mode(&part_style, self.restyle.props()), Mode::Shown)
                    .then_some((text, part_style))
            }
            None => None,
        };
        match &label {
            Some(_) => self.shows_label(graphic),
            None => self.discards_label(graphic),
        }
        out.push(Drawn {
            name: graphic.name.clone(),
            label,
            reads: match &graphic.label {
                Some(LabelSource::Field(name))
                    if matches!(self.element.get(name), Some(eval::Value::Content(_))) =>
                {
                    Some(name.clone())
                }
                _ => None,
            },
            fields: graphic.fields.clone(),
            style,
            nth,
            span: graphic.span,
        });
        true
    }

    /// A backdrop's items, styled under `parent`, those a condition shows:
    /// each primitive matched by its name and classes, as a template's
    /// primitives are, `nth` its place among its siblings.
    fn box_items(
        &mut self,
        items: &[BoxItem],
        cx: R::Cx,
        parent: &ComputedStyle,
        nth: &mut usize,
        out: &mut EcoVec<BackdropDrawn>,
    ) {
        for item in items {
            match item {
                BoxItem::If(cond, then, otherwise) => {
                    let shown = if truthy(&cond.eval(self.element)) {
                        then
                    } else {
                        otherwise
                    };
                    self.box_items(shown, cx, parent, nth, out);
                }
                BoxItem::Graphic(graphic) => self.box_graphic(graphic, cx, parent, nth, out),
            }
        }
    }

    fn box_graphic(
        &mut self,
        graphic: &BoxGraphic,
        cx: R::Cx,
        parent: &ComputedStyle,
        nth: &mut usize,
        out: &mut EcoVec<BackdropDrawn>,
    ) {
        let name = NodeName::Element(QualifiedName::unqualified(graphic.name.clone()));
        let (style, inner) =
            self.restyle
                .restyle_classed(name, graphic.classes.clone(), cx, parent, EcoVec::new());
        let place = *nth;
        *nth += 1;
        if !matches!(mode(&style, self.restyle.props()), Mode::Shown) {
            return;
        }
        if matches!(graphic.geometry, BoxGeometry::Group) {
            let mut inner_nth = 0;
            for child in &graphic.children {
                self.box_graphic(child, inner, &style, &mut inner_nth, out);
            }
            return;
        }
        let sizes = self.sizes(&style);
        out.push(BackdropDrawn {
            name: graphic.name.clone(),
            geometry: absolute(&graphic.geometry, sizes),
            classes: graphic.classes.clone(),
            style,
            nth: place,
            span: graphic.span,
        });
    }

    /// The items of a trailer, styled below the part `trailer`: `below` its
    /// element's content, a block of their own, unless it holds nothing.
    fn trailer(
        &mut self,
        items: &EcoVec<Item>,
        cx: R::Cx,
        style: &ComputedStyle,
        below: bool,
    ) -> EcoVec<Piece> {
        let (style, cx) = self
            .restyle
            .restyle(part_name(TRAILER_PART), cx, style, EcoVec::new());
        // It stands in a line, or in a block that keeps no space.
        let Some(space) = self.opens(TRAILER_PART, &style) else {
            self.leaves_out(items, &style);
            return EcoVec::new();
        };
        let at = At {
            cx,
            block: style.clone(),
            inline: style.clone(),
        };
        let children = self.items(items, &at);
        self.closes(space);
        if space.is_none() && !below {
            return children;
        }
        if space.is_none() && children.iter().all(holds_nothing) {
            return EcoVec::new();
        }
        EcoVec::from([Piece::Block(Block {
            // One in a line stays in it, with its placeholder.
            kind: if below {
                BlockKind::Trailer
            } else {
                BlockKind::Box
            },
            style,
            children,
            space,
        })])
    }

    /// Whether the display mode of the node `name`, which stands in a line,
    /// leaves it out, counting it as hidden: `none` does, and so do the
    /// modes that would keep its space, as only blocks keep theirs, which
    /// Select warns of ([`Withheld::spaceless`]).
    fn hides(&mut self, name: &str, style: &ComputedStyle) -> bool {
        match mode(style, self.restyle.props()) {
            Mode::Shown | Mode::Placeholder(_) => return false,
            Mode::None => {}
            Mode::Space(kind) => {
                let asks = (EcoString::from(name), kind);
                if !self.withheld.spaceless.contains(&asks) {
                    self.withheld.spaceless.push(asks);
                }
            }
        }
        self.hidden += 1;
        true
    }

    /// Opens the block `name`: `None` where its display mode leaves it out,
    /// else the space kept in its place, if any. A placeholder's text takes
    /// the place of what the block holds once all is placed ([`withhold`]);
    /// until then a space holds it.
    fn opens(&mut self, name: &str, style: &ComputedStyle) -> Option<Option<NodeSpace>> {
        let kind = match mode(style, self.restyle.props()) {
            Mode::Shown => return Some(None),
            Mode::Space(kind) if !self.in_line => kind,
            Mode::Placeholder(text) => {
                self.placeholders.push((self.spaces, text));
                SpaceKind::Sized
            }
            _ => {
                self.hides(name, style);
                return None;
            }
        };
        let index = self.spaces;
        self.spaces += 1;
        self.holding += 1;
        Some(Some(NodeSpace { kind, index }))
    }

    /// Closes a block that [`Self::opens`] opened.
    fn closes(&mut self, space: Option<NodeSpace>) {
        self.holding -= usize::from(space.is_some());
    }

    /// Whether hiding left a block with nothing, so that it is left out: it
    /// removed something since `before`, and what is left, `children`,
    /// holds nothing. The space of `space` and a placeholder's text are
    /// there whatever the block holds.
    fn empties(&self, before: usize, space: Option<NodeSpace>, children: &[Piece]) -> bool {
        self.hidden > before
            && !space.is_some_and(|space| space.kind == SpaceKind::Sized)
            && children.iter().all(holds_nothing)
    }

    /// Whether a node shows what it places: not where a node in a line
    /// before it held it, as content placed twice is shown where it is
    /// first placed.
    fn places(&mut self, placement: Placement) -> bool {
        let held = &self.withheld;
        if held.held.contains(&placement) || held.replaced.iter().any(|(p, _)| *p == placement) {
            return false;
        }
        if !self.placed.contains(&placement) {
            self.placed.push(placement);
        }
        true
    }

    /// What the items of a node in a line place first.
    fn holds_in_line<'i>(&self, items: impl IntoIterator<Item = &'i Item>) -> Vec<Placement> {
        fn walk<'i>(
            items: impl IntoIterator<Item = &'i Item>,
            element: &Fields<'_>,
            out: &mut Vec<Placement>,
        ) {
            for item in items {
                match item {
                    Item::Field(name)
                        if !element.spaces.contains(name)
                            && !crate::model::is_doc_own_field(
                                &element.element.name,
                                name.as_str(),
                            )
                            && matches!(element.get(name), Some(eval::Value::Content(_))) =>
                    {
                        out.push((name.clone(), None));
                    }
                    Item::Slot(name, only) => out.push((name.clone(), only.clone())),
                    Item::Inline(_, items) | Item::Box(items) | Item::Align(_, items, _) => {
                        walk(items.iter(), element, out);
                    }
                    Item::Layout(_, cells, ..) => {
                        cells
                            .iter()
                            .for_each(|cell| walk(cell.iter(), element, out));
                    }
                    Item::If(cond, then, otherwise) => {
                        let holds = truthy(&cond.eval(element));
                        walk(
                            if holds { then.iter() } else { otherwise.iter() },
                            element,
                            out,
                        );
                    }
                    _ => {}
                }
            }
        }
        let mut out = Vec::new();
        walk(items, self.element, &mut out);
        out.retain(|placement| !self.placed.contains(placement));
        out
    }

    /// Notes that a node shows the plain field `name`.
    fn shows_field(&mut self, name: &Name) {
        let shown = match self.holding {
            0 => &mut self.shown_fields,
            _ => return self.discards_field(name),
        };
        if !shown.contains(name) {
            shown.push(name.clone());
        }
    }

    /// Notes what the items of a node hold that the display mode of its
    /// style leaves out where no block keeps its space: one that asks for a
    /// space or shows a placeholder places them, so that no later node
    /// shows them.
    fn leaves_out<'i>(
        &mut self,
        items: impl IntoIterator<Item = &'i Item> + Clone,
        style: &ComputedStyle,
    ) {
        match mode(style, self.restyle.props()) {
            Mode::Shown | Mode::None => {}
            Mode::Placeholder(text) if self.holding == 0 => {
                let held = self.holds_in_line(items.clone());
                let held = held.into_iter().map(|p| (p, text.clone()));
                self.withheld.replaced.extend(held);
                self.withheld.says = true;
            }
            // The text of a placeholder in a block that is held is not
            // shown either.
            Mode::Space(_) | Mode::Placeholder(_) => {
                let held = self.holds_in_line(items.clone());
                self.withheld.held.extend(held);
            }
        }
        self.discards(items);
    }

    /// Notes the plain fields of items that a node left out holds, for the
    /// leak check ([`Withheld`]). The template's own words are no secret of
    /// an element's.
    fn discards<'i>(&mut self, items: impl IntoIterator<Item = &'i Item>) {
        for item in items {
            match item {
                Item::Field(name) => self.discards_field(name),
                Item::Inline(_, items) | Item::Box(items) | Item::Align(_, items, _) => {
                    self.discards(items);
                }
                Item::Layout(_, cells, ..) => self.discards(cells.iter().flatten()),
                Item::If(cond, then, otherwise) => {
                    let holds = truthy(&cond.eval(self.element));
                    self.discards(if holds { then } else { otherwise });
                }
                Item::Graphic(graphic) => self.discards_graphic(graphic),
                Item::Text(_)
                | Item::Counter
                | Item::Term
                | Item::Word(..)
                | Item::Slot(..)
                | Item::Rule(..)
                | Item::Space(..)
                | Item::Image(..) => {}
            }
        }
    }

    fn discards_graphic(&mut self, graphic: &Graphic) {
        self.discards_label(graphic);
        for child in &graphic.children {
            self.discards_graphic(child);
        }
    }

    fn discards_label(&mut self, graphic: &Graphic) {
        if let Some(LabelSource::Field(name)) = &graphic.label {
            self.discards_field(name);
        }
    }

    /// A plain field, which Select does not take out of the element as it
    /// does the content of a content field, with its text where it is one.
    fn discards_field(&mut self, name: &Name) {
        // The document's furniture prints its own fields all the same
        // (D-2053-1).
        if self.is_doc_own(name) {
            return;
        }
        match self.element.get(name) {
            None | Some(eval::Value::None | eval::Value::Content(_)) => return,
            Some(eval::Value::Str(text)) => self.withheld.text.push(text.clone()),
            Some(_) => {}
        }
        if !self.withheld.fields.contains(name) {
            self.withheld.fields.push(name.clone());
        }
    }

    /// Notes that a primitive's label shows its field.
    fn shows_label(&mut self, graphic: &Graphic) {
        if let Some(LabelSource::Field(name)) = &graphic.label {
            self.shows_field(name);
        }
    }

    /// A row, a stack or a grid.
    fn layout(
        &mut self,
        layout: Layout,
        cells: &[EcoVec<Item>],
        columns: &Option<Declared>,
        span: Span,
        at: &At<R::Cx>,
    ) -> Option<Block> {
        // The cells that show something; a cell whose conditions all fail,
        // inside an alignment too, is left out with its column, and a
        // layout with no cells left is no block at all.
        let shown: Vec<Vec<&Item>> = cells
            .iter()
            .map(|cell| {
                let mut flat = Vec::new();
                flatten(cell, self.element, &mut flat);
                flat
            })
            .filter(|cell| match cell[..] {
                [] => false,
                [Item::Align(_, items, _)] => {
                    let mut inner = Vec::new();
                    flatten(items, self.element, &mut inner);
                    !inner.is_empty()
                }
                _ => true,
            })
            .collect();
        if shown.is_empty() {
            return None;
        }
        let (name, kind) = match layout {
            Layout::Row => (part_name("row"), BlockKind::Row),
            Layout::Stack => (part_name("stack"), BlockKind::Box),
            Layout::Grid => (element_name("grid"), BlockKind::Grid),
        };
        let extra = match layout {
            // A cell that is aligned is as wide as what it holds, and the
            // others share what is left: `row(a, align-end(b))` sets `b`
            // at the end of the line.
            Layout::Row => {
                let tracks = shown
                    .iter()
                    .map(|cell| match cell[..] {
                        [Item::Align(..)] => Declared::Value(eval::Value::Auto),
                        [Item::Space(length, _)] => length.clone(),
                        _ => Declared::Value(eval::Value::Fraction(eval::Fraction(
                            folio_component::Scalar::new(1.0),
                        ))),
                    })
                    .collect();
                self.decls(&[("column-tracks", Declared::List(tracks))], span)
            }
            Layout::Grid => match columns {
                Some(columns) => self.decls(&[("column-tracks", columns.clone())], span),
                None => EcoVec::new(),
            },
            Layout::Stack => EcoVec::new(),
        };
        let (style, cx) = self.restyle.restyle(name, at.cx, &at.block, extra);
        let part = match layout {
            Layout::Row => "row",
            Layout::Stack => "stack",
            Layout::Grid => "grid",
        };
        let Some(space) = self.opens(part, &style) else {
            self.leaves_out(shown.iter().flatten().copied(), &style);
            return None;
        };
        let start = self.hidden;
        // A template's cells flow row by row across the grid's columns: as
        // many tracks as its computed `column-tracks` give, or one. A cell
        // that `display: none` hides by the rules that do not test its
        // place (nor those of the cells before it) takes no place, as in
        // a grid of the document (SPEC §7.4), and is left out; a cell
        // hidden by its place keeps it and is left out. None is in a header
        // row, which a template's grid has none of.
        let places: Vec<Option<CellPlace>> = match layout {
            Layout::Grid => {
                let count = super::tree::column_count(&style, self.restyle.props())
                    .clamp(1, crate::text::MAX_TRACKS);
                // The cells are probed as the cells before them make them,
                // with no places, as a grid of the document is.
                let none = vec![CellPlace::default(); shown.len()];
                let mut placed = 0;
                (0..shown.len())
                    .map(|i| {
                        let (probe, _) =
                            self.restyle
                                .restyle_cell(cx, &style, CellPlace::default(), &none[..i]);
                        if displays_none(&probe, self.restyle.props()) {
                            return None;
                        }
                        let from_one = |n: usize| u32::try_from(n + 1).unwrap_or(u32::MAX);
                        let place = CellPlace {
                            column: from_one(placed % count),
                            row: from_one(placed / count),
                            header: Some(false),
                        };
                        placed += 1;
                        Some(place)
                    })
                    .collect()
            }
            Layout::Row | Layout::Stack => Vec::new(),
        };
        let cells: Vec<(Piece, bool)> = shown
            .iter()
            .enumerate()
            .filter_map(|(i, cell)| match layout {
                // A `space(..)` cell of a row holds nothing on purpose.
                Layout::Row => Some((
                    self.row_cell(cell, cx, &style),
                    !matches!(cell[..], [Item::Space(..)]),
                )),
                Layout::Grid => {
                    // A cell the probe hid stays hidden, though rules that
                    // see the places of the cells before it might show it
                    // again: it has no place to be shown in.
                    let Some(place) = places[i] else {
                        self.hidden += 1;
                        self.discards(cell.iter().copied());
                        return None;
                    };
                    let before: Vec<_> = (places[..i].iter())
                        .map(|place| place.unwrap_or_default())
                        .collect();
                    let (cell_style, cell_cx) =
                        self.restyle.restyle_cell(cx, &style, place, &before);
                    let Some(space) = self.opens("cell", &cell_style) else {
                        self.leaves_out(cell.iter().copied(), &cell_style);
                        return None;
                    };
                    let mut children = EcoVec::new();
                    let inner = At {
                        cx: cell_cx,
                        block: cell_style.clone(),
                        inline: cell_style.clone(),
                    };
                    for item in cell {
                        self.item(item, &inner, &mut children);
                    }
                    self.closes(space);
                    Some((
                        Piece::Block(Block {
                            kind: BlockKind::Cell,
                            style: cell_style,
                            children,
                            space,
                        }),
                        true,
                    ))
                }
                Layout::Stack => {
                    let before = self.hidden;
                    let item_style = self.restyle.plain(&style, EcoVec::new());
                    let mut children = EcoVec::new();
                    let inner = At {
                        cx,
                        block: item_style.clone(),
                        inline: item_style.clone(),
                    };
                    for item in cell {
                        self.item(item, &inner, &mut children);
                    }
                    // An item hiding leaves with nothing is left out.
                    if self.hidden > before && children.iter().all(holds_nothing) {
                        return None;
                    }
                    Some((
                        Piece::Block(Block {
                            kind: BlockKind::Box,
                            style: item_style,
                            children,
                            space: None,
                        }),
                        true,
                    ))
                }
            })
            .collect();
        // What its cells hold may all be hidden. A row or grid keeps a
        // cell left with nothing in its column, but one whose cells, a
        // row's `space(..)` cells aside, hiding leaves with nothing is no
        // block either.
        self.closes(space);
        if self.hidden > start
            && !space.is_some_and(|space| space.kind == SpaceKind::Sized)
            && cells
                .iter()
                .all(|(piece, counts)| !counts || holds_nothing(piece))
        {
            return None;
        }
        let children = cells.into_iter().map(|(piece, _)| piece).collect();
        Some(Block {
            kind,
            style,
            children,
            space,
        })
    }

    /// A cell of a row. A cell that is aligned takes the alignment, and one
    /// that holds a badge alone is the badge's box, so that the badge's
    /// padding, border and background frame its text.
    fn row_cell(&mut self, cell: &[&Item], cx: R::Cx, row: &ComputedStyle) -> Piece {
        let (align, inner): (Option<(&str, Span)>, Vec<&Item>) = match cell {
            [Item::Align(align, items, span)] => {
                let mut flat = Vec::new();
                flatten(items, self.element, &mut flat);
                (Some((*align, *span)), flat)
            }
            _ => (None, cell.to_vec()),
        };
        let extra = match align {
            Some((align, span)) => self.decls(&[("align", Declared::Keyword(name(align)))], span),
            None => EcoVec::new(),
        };
        // A space in a row is the width of its column, not a height.
        if let [Item::Space(..)] = inner[..] {
            return Piece::Block(Block {
                kind: BlockKind::Cell,
                style: self.restyle.plain(row, extra),
                children: EcoVec::new(),
                space: None,
            });
        }
        if let [Item::Inline(Inline::Badge, items)] = inner[..] {
            let (style, badge_cx) =
                self.restyle
                    .restyle(part_name("badge"), cx, row, extra.clone());
            // A hidden badge leaves its cell, which keeps its column, empty.
            let Some(space) = self.opens("badge", &style) else {
                self.leaves_out(items, &style);
                return Piece::Block(Block {
                    kind: BlockKind::Cell,
                    style: self.restyle.plain(row, extra),
                    children: EcoVec::new(),
                    space: None,
                });
            };
            let at = At {
                cx: badge_cx,
                block: style.clone(),
                inline: style.clone(),
            };
            let children = self.items(items, &at);
            self.closes(space);
            return Piece::Block(Block {
                kind: BlockKind::Cell,
                style,
                children,
                space,
            });
        }
        let style = self.restyle.plain(row, extra);
        let at = At {
            cx,
            block: style.clone(),
            inline: style.clone(),
        };
        let mut children = EcoVec::new();
        for item in inner {
            self.item(item, &at, &mut children);
        }
        Piece::Block(Block {
            kind: BlockKind::Cell,
            style,
            children,
            space: None,
        })
    }

    /// Declarations of built-in properties, made by a primitive at `span`.
    fn decls(&self, values: &[(&str, Declared)], span: Span) -> EcoVec<Decl> {
        let props = self.restyle.props();
        values
            .iter()
            .map(|(name, value)| Decl {
                prop: props.builtin(name),
                value: DeclValue::Value(value.clone()),
                span,
            })
            .collect()
    }

    fn font_size(&self, style: &ComputedStyle) -> folio_component::Abs {
        let props = self.restyle.props();
        match style.value(props, props.builtin("font-size")) {
            Some(folio_component::Value::Length(size)) => *size,
            _ => folio_component::Abs::pt(11.0),
        }
    }

    /// The font size of a style and its root size (D-1635-1).
    fn sizes(&self, style: &ComputedStyle) -> super::Sizes {
        super::Sizes {
            font: self.font_size(style),
            root: style.root_size(),
        }
    }
}

/// Whether a length can be a drawing's unit, as `#draw`'s `unit` can:
/// positive, of at most 1000pt, 100em and 100rem.
fn unit_fits(length: &eval::Length) -> bool {
    let (abs, em, rem) = (length.abs.to_pt(), length.em.get(), length.rem.get());
    abs >= 0.0
        && em >= 0.0
        && rem >= 0.0
        && (abs > 0.0 || em > 0.0 || rem > 0.0)
        && abs <= 1000.0
        && em <= 100.0
        && rem <= 100.0
}

/// The items of a cell with its conditions decided for an element.
fn flatten<'a>(items: &'a [Item], element: &Fields<'_>, out: &mut Vec<&'a Item>) {
    for item in items {
        match item {
            Item::If(cond, then, otherwise) => {
                let shown = if truthy(&cond.eval(element)) {
                    then
                } else {
                    otherwise
                };
                flatten(shown, element, out);
            }
            other => out.push(other),
        }
    }
}

fn element_name(name: &str) -> NodeName {
    NodeName::Element(QualifiedName::unqualified(
        Name::new(name).expect("an identifier"),
    ))
}

fn part_name(name: &str) -> NodeName {
    NodeName::Part(Name::new(name).expect("an identifier"))
}

fn name(text: &str) -> Name {
    Name::new(text).expect("an identifier")
}

/// The template of an element, among those that render it, by its
/// computed `template`: the default template for `auto`, the named
/// template for a name, and none for `none`. Of several with one name,
/// the one of the highest priority.
pub(super) fn choose<'t>(
    templates: &'t [Arc<Template>],
    element: &QualifiedName,
    name: Option<&str>,
) -> Option<&'t Arc<Template>> {
    templates
        .iter()
        .filter(|t| &t.element == element && t.name.as_ref().map(|n| n.as_str()) == name)
        .max_by_key(|t| t.priority)
}
