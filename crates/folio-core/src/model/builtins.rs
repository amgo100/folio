//! The built-in elements (SPEC §4.2, §7.5, §7.6, §7.8): their schemas, and which
//! of them content can call.

use std::sync::LazyLock;

use ecow::EcoVec;
use folio_component::{
    Body, ContentKind, CounterDecl, ElementKind, ElementSchema, FieldDecl, FieldType, Name,
    QualifiedName, Value,
};

/// A built-in element.
#[derive(Debug, Clone, Eq, PartialEq, Hash)]
pub struct Builtin {
    /// Its schema.
    pub schema: ElementSchema,
    /// Whether content can call it: `#figure(..)[..]`. The others are made
    /// by markup (`heading`, `strong`) or by the document model
    /// (`paragraph`, `section`, `list`).
    pub callable: bool,
}

/// The built-in elements, in a fixed order.
pub fn builtins() -> &'static [Builtin] {
    &BUILTINS
}

/// The built-in element with a name.
pub fn builtin(name: &str) -> Option<&'static Builtin> {
    BUILTINS.iter().find(|b| b.schema.name.as_str() == name)
}

/// Whether an element name is the built-in `speaker`, the speaker notes
/// of a slide (SPEC §10.1, D-1014-4).
pub fn is_speaker(name: &QualifiedName) -> bool {
    name.namespace.is_none() && name.name.as_str() == "speaker"
}

/// Whether an element name is the built-in `blackout`, which makes steps of
/// its slide black (SPEC §10.1, D-2277-1).
pub fn is_blackout(name: &QualifiedName) -> bool {
    name.namespace.is_none() && name.name.as_str() == "blackout"
}

/// Whether an instance of a kind is a block in the flow, rather than
/// inline content in a paragraph. A note is anchored to its line, so it is
/// inline.
pub fn is_block(kind: ElementKind) -> bool {
    matches!(
        kind,
        ElementKind::Block | ElementKind::Float | ElementKind::Slide
    )
}

static BUILTINS: LazyLock<Vec<Builtin>> = LazyLock::new(|| {
    use ContentKind::{Blocks, Inline};
    use ElementKind::{Block, Float, Note};

    let content = |kind| Body::Content(kind);
    vec![
        // The document: its fields come from `#doc(..)`, its body is the
        // content of the entry file.
        element("doc", Block, true)
            .fields([
                optional("title", FieldType::Content),
                optional("subject", FieldType::Str),
            ])
            .body(content(Blocks))
            .build(),
        element("paragraph", Block, false)
            .body(content(Inline))
            .build(),
        element("heading", Block, true)
            .fields([FieldDecl::with_default(
                name("level"),
                FieldType::Int,
                Value::Int(1),
            )])
            .body(content(Inline))
            .counter()
            .ref_key("section")
            .build(),
        // A heading and the blocks after it, up to the next heading of the
        // same or a higher level; or, written as `#section[..]`, its
        // content, which takes its first heading's level, or is one level
        // deeper than the section around it (D-1176-1 = B, D-1176-2 = A).
        // The document model sets `level` either way.
        element("section", Block, true)
            .fields([FieldDecl::with_default(
                name("level"),
                FieldType::Int,
                Value::None,
            )])
            .body(content(Blocks))
            .build(),
        element("emph", ElementKind::Inline, true)
            .body(content(Inline))
            .build(),
        element("strong", ElementKind::Inline, true)
            .body(content(Inline))
            .build(),
        element("list", Block, false).body(content(Blocks)).build(),
        element("list-item", Block, false)
            .body(content(Blocks))
            .build(),
        element("enum", Block, false).body(content(Blocks)).build(),
        element("enum-item", Block, false)
            .fields([optional("number", FieldType::Int)])
            .body(content(Blocks))
            .build(),
        element("terms", Block, false).body(content(Blocks)).build(),
        element("terms-item", Block, false)
            .fields([FieldDecl::required(name("term"), FieldType::Content)])
            .body(content(Blocks))
            .build(),
        // A number a script shows in markup (SPEC §4.4, D-575-2): `value`
        // is the number as a literal, which the text stage writes in the
        // format of the language of its text; its body is the number with
        // a decimal point, for the stages that read content as plain text.
        // Only evaluation makes it.
        element(crate::eval::SCRIPT_NUMBER, ElementKind::Inline, false)
            .fields([FieldDecl::required(name("value"), FieldType::Str)])
            .body(content(Inline))
            .build(),
        // A date a script shows in markup (SPEC §4.4, #716): `value` is the
        // date as `2026-11-24`, which the text stage writes in the long form
        // of the language of its text; its body is that form in the
        // document's language. Only evaluation makes it.
        element(crate::eval::SCRIPT_DATE, ElementKind::Inline, false)
            .fields([FieldDecl::required(name("value"), FieldType::Str)])
            .body(content(Inline))
            .build(),
        element("raw", ElementKind::Inline, true)
            .fields([
                FieldDecl::required(name("text"), FieldType::Str),
                FieldDecl::with_default(name("block"), FieldType::Bool, Value::Bool(false)),
                optional("lang", FieldType::Str),
            ])
            .positional(["text"])
            .build(),
        // An equation (SPEC §8.1). Evaluation adds its formula of the math
        // tree as the field `tree`, a value no field type describes, so the
        // schema leaves it out; until LaTeX input is read into the same
        // tree (#41), `tex` holds a LaTeX equation's source instead.
        // Display equations step the counter `equation`, not one named
        // after the element (SPEC §4.5). `numbers` holds a `script-number`
        // element for each number a script placed in the formula, in order,
        // so that styles reach them (SPEC §4.4, D-660-1); Select sets the
        // formula's numbers as they show.
        element("math", ElementKind::Inline, false)
            .fields([
                FieldDecl::with_default(name("block"), FieldType::Bool, Value::Bool(false)),
                optional("tex", FieldType::Str),
                optional("numbers", FieldType::Content),
            ])
            .counter()
            .ref_key("equation")
            .build(),
        element("figure", Float, true)
            .fields([optional("caption", FieldType::Content)])
            .positional(["body", "caption"])
            .body(content(Blocks))
            .counter()
            .ref_key("figure")
            .build(),
        element("image", ElementKind::Inline, true)
            .fields([
                FieldDecl::required(name("path"), FieldType::Str),
                optional("alt", FieldType::Str),
                // Its own centre and baseline (SPEC §7.1, D-965-3), as
                // shares of its box, which evaluation checks.
                optional("center", FieldType::Any),
                optional("baseline", FieldType::Any),
            ])
            .positional(["path"])
            .build(),
        // An icon (SPEC §7.2, #1642): an image beside words, `1em` high
        // by the base stylesheet, an SVG drawing in it painting
        // `currentColor` in the colour of its text.
        element("icon", ElementKind::Inline, true)
            .fields([
                FieldDecl::required(name("path"), FieldType::Str),
                optional("alt", FieldType::Str),
                // Its own centre and baseline (SPEC §7.1, D-965-3), as
                // shares of its box, which evaluation checks.
                optional("center", FieldType::Any),
                optional("baseline", FieldType::Any),
            ])
            .positional(["path"])
            .build(),
        // A horizontal space of a set width (SPEC §4.2, D-1345-1). Evaluation
        // adds a body, the space it is in plain text, which the stages that
        // read content as text take.
        element(crate::eval::HSPACE, ElementKind::Inline, true)
            .fields([
                FieldDecl::required(name("amount"), FieldType::Length).with_layout_data(true),
                FieldDecl::with_default(name("breakable"), FieldType::Bool, Value::Bool(true)),
            ])
            .positional(["amount"])
            .build(),
        // A footnote (SPEC §7.8): a marker at its anchor, and its blocks
        // at the foot of the anchor's page.
        element("footnote", Note, true)
            .body(content(Blocks))
            .counter()
            .build(),
        // Margin notes (SPEC §7.6): set in the margin column beside the
        // line of their anchor, or as footnotes where a page has none. A
        // margin figure is numbered and referred to as a figure (D-81-5).
        element("sidenote", Note, true)
            .body(content(Blocks))
            .counter()
            .build(),
        element("marginfigure", Note, true)
            .fields([optional("caption", FieldType::Content)])
            .positional(["body", "caption"])
            .body(content(Blocks))
            .counter()
            .ref_key("figure")
            .build(),
        // A cross-reference (SPEC §4.5): `@label` in markup, or
        // `#ref(<label>, form: "page")` for the page its target is on.
        element("ref", ElementKind::Inline, true)
            .fields([
                FieldDecl::required(name("target"), FieldType::Ref),
                optional("supplement", FieldType::Content),
                // `number` where it is not given.
                optional(
                    "form",
                    FieldType::Choice(["number".into(), "page".into()].into_iter().collect()),
                ),
            ])
            .positional(["target", "supplement"])
            .build(),
        // An address that opens when clicked (SPEC §4.2, §11.1): written
        // in text (`https://…`), or called with text of its own.
        element("link", ElementKind::Inline, true)
            .fields([FieldDecl::required(name("dest"), FieldType::Str)])
            .body(content(Inline))
            .positional(["dest"])
            .build(),
        // An error marker (SPEC §12.2): it stands where a construct failed
        // to parse or evaluate, so the rest of the document still compiles.
        // Its body is what it shows, and stylesheets style it as
        // `error { .. }`.
        element("error", ElementKind::Inline, false)
            .fields([FieldDecl::required(name("message"), FieldType::Str)])
            .body(content(Inline))
            .build(),
        // A styled span or block (SPEC §5.4): a local override whose
        // fields are style properties (D-341-3), so it declares none of
        // its own. The evaluator makes an instance whose body holds blocks
        // a block.
        element("styled", ElementKind::Inline, true)
            .body(content(Inline))
            .build(),
        // Content for one variant, or for all but one (SPEC §6.2):
        // `#in-variant("markscheme")[Accept 7.2 to 7.4 m.]`. A call may
        // also name several variants, or switches (`audience: "teacher"`,
        // D-1329-1), which evaluation gathers in the fields `variants` and
        // `switches` (`eval::element`). The Select
        // stage leaves it out of the variants it is not for; elsewhere it
        // is styled like any element (`in-variant { .. }`). Its kind is
        // chosen per instance: a block where its body holds a paragraph
        // break or a block, whose body is then blocks, and inline
        // otherwise (evaluation's `element`, the document model).
        element("in-variant", ElementKind::Inline, true)
            .fields(variant_condition())
            .positional(["variant", "body"])
            .body(content(Inline))
            .build(),
        element("except-variant", ElementKind::Inline, true)
            .fields(variant_condition())
            .positional(["variant", "body"])
            .body(content(Inline))
            .build(),
        // Tables and layout grids (SPEC §7.4): a `grid` holds cells. Each
        // block of its body is a cell, a `cell` element or another block
        // standing for a cell of its own, placed by auto-flow, row by
        // row. The tracks are the layout hint and property
        // `column-tracks`, and the property `row-tracks`.
        element("grid", Block, true)
            .fields([
                FieldDecl::with_default(name("header-rows"), FieldType::Int, Value::Int(0)),
                // Data rows (SPEC §7.4): an array of rows, each an array of
                // cells, and a header row, or `auto` for the first row of
                // `rows`. Evaluation turns them into cells before the
                // body's (`eval::grid`), so no instance keeps them.
                optional(
                    "rows",
                    FieldType::Array(Box::new(FieldType::Array(Box::new(FieldType::Content)))),
                ),
                optional("header", FieldType::Array(Box::new(FieldType::Content))),
            ])
            .body(content(Blocks))
            .build(),
        // A cell of a grid: it spans `colspan` columns and `rowspan` rows,
        // and stands at column `column` and row `row`, counted from 1,
        // where they are given.
        element("cell", Block, true)
            .fields([
                FieldDecl::with_default(name("colspan"), FieldType::Int, Value::Int(1)),
                FieldDecl::with_default(name("rowspan"), FieldType::Int, Value::Int(1)),
                optional("column", FieldType::Int),
                optional("row", FieldType::Int),
            ])
            .body(content(Blocks))
            .build(),
        // Queries (SPEC §4.5): `#outline(heading)` and `#list-of(figure)`
        // list the instances of an element the variant shows, and
        // `#total(question, "marks")` sums a field over them, on the
        // numbering group's common tree.
        element("outline", Block, true)
            .fields([FieldDecl::required(name("target"), FieldType::Element)])
            .positional(["target"])
            .build(),
        // With a body, `#list-of(question)[| #counter() | #field("marks") |]`
        // sets the body once for each instance (D-1328-1): the document
        // model makes the entries ([`super::listed`]).
        element("list-of", Block, true)
            .fields([FieldDecl::required(name("target"), FieldType::Element)])
            .positional(["target"])
            .body(content(Blocks))
            .build(),
        // What `counter()`, `term()` and `field(..)` show of an entry's
        // instance in the body of a `list-of` (SPEC §4.5): only evaluation
        // makes it, and the document model gives it its instance.
        element(super::listed::LIST_VALUE, ElementKind::Inline, false)
            .fields([
                FieldDecl::required(name("show"), FieldType::Str),
                optional("field", FieldType::Str),
                // The word for the field's number, by its form (D-2257-1).
                optional("one", FieldType::Str),
                optional("few", FieldType::Str),
                optional("many", FieldType::Str),
                optional("target", FieldType::Str),
                optional("instance", FieldType::Int),
            ])
            .build(),
        // `#collected("schemes")` prints the elements a stylesheet collects
        // under that name (SPEC §6.2, D-1335-1), in entries that the
        // document model and Select make ([`super::collected`]).
        element(super::collected::COLLECTED, Block, true)
            .fields([FieldDecl::required(name("name"), FieldType::Str)])
            .positional(["name"])
            .body(content(Blocks))
            .build(),
        element(super::collected::SLOT, Block, false).build(),
        element(super::collected::ENTRY, Block, false)
            .fields([optional(super::collected::HEADER, FieldType::Content)])
            .body(content(Blocks))
            .build(),
        element("total", ElementKind::Inline, true)
            .fields([
                FieldDecl::required(name("target"), FieldType::Element),
                FieldDecl::required(name("field"), FieldType::Str),
            ])
            .positional(["target", "field"])
            .build(),
        // A slide (SPEC §10.1, §11.3): `#slide[..]` holds the blocks of one
        // slide, and only it makes one (D-1014-1).
        element("slide", ElementKind::Slide, true)
            .body(content(Blocks))
            .build(),
        // Speaker notes (SPEC §10.1, §11.3, D-1014-4): `#speaker[..]`
        // holds the notes of the slide it stands in, and stands only in a
        // `#slide`. Its slide role is always `notes`: it is never on a
        // slide's pages, PPTX writes it to the slide's notes page, and a
        // handout leaves it out. `#speaker("3")[..]` holds the notes of
        // those steps, which it adds to the slide where it has fewer.
        element("speaker", Block, true)
            .fields([optional("on", FieldType::Str)])
            .positional(["on", "body"])
            .body(content(Blocks))
            .build(),
        // A black screen (SPEC §10.1, D-2277-1): `#blackout("3")` makes
        // step 3 of the slide it stands in an empty black page, and
        // `#blackout` all of them. Like speaker notes, it stands only in a
        // `#slide` and is on none of its pages.
        element("blackout", Block, true)
            .fields([optional("on", FieldType::Str)])
            .positional(["on"])
            .build(),
        // Step controls (SPEC §10.1): `#pause` shows what follows it on its
        // slide from the next step; `#only(on: "2-4")[..]` is present on
        // those steps only, `#uncover(on: "3-")[..]` keeps its space and is
        // visible from step 3, and `#alert(on: "4")[..]` is emphasised on
        // step 4. Like content for some variants, each of the three is a
        // block where its body holds blocks and inline otherwise.
        element("pause", ElementKind::Inline, true).build(),
        element("only", ElementKind::Inline, true)
            .fields([FieldDecl::required(name("on"), FieldType::Str)])
            .positional(["on", "body"])
            .body(content(Inline))
            .build(),
        element("uncover", ElementKind::Inline, true)
            .fields([FieldDecl::required(name("on"), FieldType::Str)])
            .positional(["on", "body"])
            .body(content(Inline))
            .build(),
        element("alert", ElementKind::Inline, true)
            .fields([FieldDecl::required(name("on"), FieldType::Str)])
            .positional(["on", "body"])
            .body(content(Inline))
            .build(),
        // A live region (SPEC §10.6): `#live(samples: .., bind: ..,
        // (angle, speed) => [..])` is the content its function makes from
        // the inputs in scope and the values it binds. Evaluation fills
        // its body with that content at the inputs' defaults, and keeps
        // its renderings at its samples beside it; `reserve` is a layout
        // hint, the box it occupies.
        element("live", Block, true)
            .fields([
                FieldDecl::required(name("func"), FieldType::Function),
                optional("samples", FieldType::Any),
                optional("bind", FieldType::Any),
                optional("seed", FieldType::Any),
                optional("partial", FieldType::Bool),
            ])
            .positional(["func"])
            .body(content(Blocks))
            .build(),
        // Continuous animation (SPEC §10.3): `#animate(from: 0s, to: 2.4s,
        // duration: 4s, start: on-step(2), t => [..])` is what its function
        // makes of the time `t`. Evaluation fills its body with its final
        // state, at `t = to`, which static targets show; `start` is a start
        // condition (`none` starts it on a click) and `retrigger` what a
        // repeated trigger does. It is a block where its content holds
        // blocks.
        element("animate", ElementKind::Inline, true)
            .fields([
                FieldDecl::required(name("func"), FieldType::Function),
                // Durations, which evaluation checks after it rules out a
                // value published at runtime (§10.6).
                FieldDecl::with_default(name("from"), FieldType::Any, Value::Duration(0.0.into())),
                FieldDecl::required(name("to"), FieldType::Any),
                optional("duration", FieldType::Any),
                optional("start", FieldType::Any),
                FieldDecl::with_default(
                    name("retrigger"),
                    FieldType::Choice(EcoVec::from(["restart".into(), "ignore".into()])),
                    Value::Str("restart".into()),
                ),
                optional("independent", FieldType::Any),
            ])
            .positional(["func"])
            .body(content(Inline))
            .build(),
        // A rendering of a live region at a sample, or an input's caption
        // at one (SPEC §10.6): evaluation makes them, and Select keeps
        // those of the sample a build shows. `sample` is 0 for the
        // defaults. It is a block where its content holds blocks, and inline
        // otherwise, as `#only` is.
        element("live-rendering", ElementKind::Inline, false)
            .fields([
                FieldDecl::required(name("sample"), FieldType::Int),
                optional("except", FieldType::Any),
                optional("check", FieldType::Any),
                optional("grid", FieldType::Bool),
            ])
            .body(content(Inline))
            .build(),
        // Drawings (SPEC §9.1): `#draw` places the graphic primitives of
        // its body on a coordinate system `unit` long per unit, `y`
        // growing upwards, and is laid out as one object. Geometry is
        // content in every formatting mode (§9.5); how it looks comes from
        // the graphic properties (§9.2). `alt` describes it, as an image's
        // does (SPEC §9.4, §11.1).
        element("draw", Block, true)
            .fields([
                FieldDecl::with_default(
                    name("unit"),
                    FieldType::Length,
                    Value::Length(folio_component::Abs::cm(1.0)),
                )
                .with_layout_data(true),
                optional("alt", FieldType::Str),
                // Its own centre and baseline, in its coordinates (SPEC
                // §7.1, D-965-3).
                optional("center", FieldType::Array(Box::new(FieldType::Number))),
                optional("baseline", FieldType::Number),
            ])
            .body(content(Blocks))
            .build(),
        // A shape: `#shape(rect((0, 0), (3, 1.5)))`. A geometry function
        // gives `geometry` and its `points` (and `radius` or `radii`),
        // which evaluation spreads into the fields (`eval::graphic`).
        element("shape", Block, true)
            .fields([
                FieldDecl::required(
                    name("geometry"),
                    FieldType::Choice(
                        ["rect", "circle", "ellipse", "polygon", "polyline"]
                            .into_iter()
                            .map(Into::into)
                            .collect(),
                    ),
                ),
                points("points"),
                optional("radius", FieldType::Number),
                optional("radii", FieldType::Array(Box::new(FieldType::Number))),
                optional("label", FieldType::Content),
                side(),
            ])
            .positional(["geometry"])
            .build(),
        // A line through points, straight or smooth, open or closed:
        // `#path((0, 0), (1, 1), (2, 0), smooth: true)`.
        element("path", Block, true)
            .fields([
                points("points"),
                FieldDecl::with_default(name("closed"), FieldType::Bool, Value::Bool(false)),
                FieldDecl::with_default(name("smooth"), FieldType::Bool, Value::Bool(false)),
                optional("label", FieldType::Content),
                side(),
            ])
            .build(),
        // An arrow from its first point to its last.
        element("arrow", Block, true)
            .fields([
                points("points"),
                optional("label", FieldType::Content),
                side(),
            ])
            .build(),
        // Text or maths at a point: `#label((1, 2))[$v_0$]`.
        element("label", Block, true)
            .fields([
                FieldDecl::required(name("at"), FieldType::Array(Box::new(FieldType::Number))),
                side(),
            ])
            .positional(["at", "body"])
            .body(content(Inline))
            .build(),
        // An axis from its first point to its second, with ticks at the
        // values `ticks` lists, or every `step` across `range`, labelled
        // with their values, and unlabelled minor ticks at the values
        // `minor` lists; `range` is the values at its ends, `0` to its
        // length where it is not given. Its ticks are styled as its parts
        // `tick` and `minor-tick`, minor ticks hidden by default.
        element("axis", Block, true)
            .fields([
                points("points"),
                optional("range", FieldType::Array(Box::new(FieldType::Number))),
                optional("ticks", FieldType::Array(Box::new(FieldType::Number))),
                optional("step", FieldType::Number),
                optional("minor", FieldType::Array(Box::new(FieldType::Number))),
                optional("label", FieldType::Content),
                side(),
            ])
            .build(),
        // Graph paper between two corners: the levels its `grid-levels`
        // lists, at their printed size whatever scales the drawing
        // (D-1337-1).
        element("grid-paper", Block, true)
            .fields([
                points("points"),
                optional("label", FieldType::Content),
                side(),
            ])
            .build(),
        // Primitives drawn and styled together: properties set on a group
        // reach what it holds (SPEC §9.2). With `legend: true`, what it
        // holds are a legend's entries, each a group of a sample and a
        // label, laid out in a corner of the drawing (SPEC §9.3).
        element("group", Block, true)
            .fields([FieldDecl::with_default(
                name("legend"),
                FieldType::Bool,
                Value::Bool(false),
            )])
            .body(content(Blocks))
            .build(),
    ]
});

/// The graphic primitives of SPEC §9.1, which only a drawing draws.
pub const GRAPHIC_PRIMITIVES: [&str; 7] = [
    "path",
    "shape",
    "arrow",
    "label",
    "axis",
    "grid-paper",
    "group",
];

/// A field of points: an array of points, each an array of two numbers.
fn points(field: &str) -> FieldDecl {
    FieldDecl::required(
        name(field),
        FieldType::Array(Box::new(FieldType::Array(Box::new(FieldType::Number)))),
    )
}

fn name(text: &str) -> Name {
    Name::new(text).expect("built-in names are identifiers")
}

/// The field `label-side` of a primitive: the side of its anchor its
/// label prefers (SPEC §9.3), which the property `label-side` overrides
/// where a rule sets it. It is not `side`, a layout hint of every element.
fn side() -> FieldDecl {
    optional(
        "label-side",
        FieldType::Choice(
            [
                "center",
                "above",
                "below",
                "left",
                "right",
                "above-left",
                "above-right",
                "below-left",
                "below-right",
            ]
            .into_iter()
            .map(Into::into)
            .collect(),
        ),
    )
}

/// What `#in-variant` and `#except-variant` name (SPEC §6.2): one variant,
/// several, any of which is enough, or switches, each with a value or an
/// array of values, all of which must match. `variant` is declared required,
/// so that an editor writes it in a new call and does not remove it from
/// one; evaluation takes any of the three.
fn variant_condition() -> [FieldDecl; 3] {
    [
        FieldDecl::required(name("variant"), FieldType::Str),
        optional("variants", FieldType::Array(Box::new(FieldType::Str))),
        optional("switches", FieldType::Dict(Box::new(FieldType::Any))),
    ]
}

fn optional(field: &str, ty: FieldType) -> FieldDecl {
    FieldDecl::with_default(name(field), ty, Value::None)
}

fn element(text: &str, kind: ElementKind, callable: bool) -> Builder {
    Builder(Builtin {
        schema: ElementSchema::new(name(text), kind),
        callable,
    })
}

struct Builder(Builtin);

impl Builder {
    fn fields(mut self, fields: impl IntoIterator<Item = FieldDecl>) -> Self {
        self.0.schema.fields = fields.into_iter().collect();
        self
    }

    fn positional<const N: usize>(mut self, fields: [&str; N]) -> Self {
        self.0.schema.positional = fields.into_iter().map(name).collect::<EcoVec<_>>();
        self
    }

    fn body(mut self, body: Body) -> Self {
        self.0.schema.body = body;
        self
    }

    fn counter(mut self) -> Self {
        self.0.schema.counter = Some(CounterDecl::default());
        self
    }

    fn ref_key(mut self, key: &str) -> Self {
        self.0.schema.ref_key = Some(name(key));
        self
    }

    fn build(self) -> Builtin {
        self.0
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use folio_component::{BODY, UNIVERSAL_FIELDS};

    /// The built-in schemas obey the rules the registry checks for
    /// components.
    #[test]
    fn schemas_are_well_formed() {
        let mut names = Vec::new();
        for builtin in builtins() {
            let schema = &builtin.schema;
            assert!(!names.contains(&schema.name), "{} twice", schema.name);
            names.push(schema.name.clone());
            for field in &schema.fields {
                let field_name = field.name.as_str();
                assert!(!UNIVERSAL_FIELDS.contains(&field_name), "{field_name}");
                assert_ne!(field_name, BODY);
                assert_eq!(
                    field.ty.is_presentational(),
                    field.layout_data,
                    "{field_name}"
                );
                if let Some(default) = &field.default {
                    assert!(field.ty.accepts(default), "{field_name}");
                }
            }
            for positional in &schema.positional {
                assert!(
                    positional.as_str() == BODY || schema.field(positional.as_str()).is_some(),
                    "{positional}"
                );
            }
        }
        let figure = builtin("figure").unwrap();
        assert_eq!(
            figure.schema.positional_order().collect::<Vec<_>>(),
            ["body", "caption"]
        );
        assert!(builtin("paragraph").is_some_and(|b| !b.callable));
    }
}
