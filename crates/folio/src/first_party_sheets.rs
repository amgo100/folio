// The default stylesheets of the first-party components, compiled:
// written by the test `component_rules` of `folio-core` (see its
// `style/base.rs`), not by hand, and handed to the core when the
// components are registered. `FOLIO_BLESS=1 cargo test -p folio-core
// --test it component_rules::` writes it again.

#![allow(clippy::all)]

use folio_core::style::precompiled::*;

#[rustfmt::skip]
pub(crate) const SHEETS: &[Precompiled] = &[
    Precompiled { component: "plot", text: TEXT_0, items: 13, rules: sheet_0 },
    Precompiled { component: "inputs", text: TEXT_1, items: 0, rules: sheet_1 },
    Precompiled { component: "multicol", text: TEXT_2, items: 0, rules: sheet_2 },
    Precompiled { component: "media", text: TEXT_3, items: 2, rules: sheet_3 },
    Precompiled { component: "draw3d", text: TEXT_4, items: 11, rules: sheet_4 },
];

// The default stylesheet of the component `plot`.
#[rustfmt::skip]
const TEXT_0: &str = "// The default look of plots (SPEC §13.3): series in a palette of colours\n// that print apart in greyscale too, axes in ink, gridlines (graph paper)\n// left out until a rule shows them, on which labels may stand.\nplot     { palette: #1f5fa8, #c0392b, #2e8540, #7d3c98; font-size: 9pt; }\nseries   { stroke-width: 1pt; line-join: round; }\nplot axis { stroke: 0.6pt #1a1a1a; }\ngridline { display: none; stroke: 0.3pt #b0b0b0; label-avoid: none; }\n// Graph paper at its printed size, left out until a rule shows it; `square`\n// sets the plot's ticks on its lines.\nplot grid-paper { display: none; }\n// A data series' points carry its symbols (`series.measured point`), so its\n// line marks none of its own. Error bars are lines of their own, with a bar\n// at each end, in the series' colour: solid and drawn even where the series\n// has no line (`stroke: none`).\nseries > path { symbol: none; }\nerrorbar { stroke: 0.6pt solid; dash: solid; symbol: none; head: bar; tail: bar; }\n// An end of an error bar that the plot's edge cuts off is no end of the\n// error, so it has no bar.\nerrorbar > path.cut-tail { tail: none; }\nerrorbar > path.cut-head { head: none; }\n// The names of an axis of categories stand below their places.\nplot label.category { label-side: below; }\n// A fit's curve is dashed and drawn even where its series has no line.\nfit { stroke: 0.8pt dashed; stroke-width: 0.8pt; dash: dashed; symbol: none; }\n// A legend lists the series and fits that have a `name`, framed in a\n// light line on white, so that it stands clear of the gridlines behind it.\nlegend { stroke: 0.4pt #b0b0b0; fill: #ffffff; }\nlegend > group { padding: 3pt 4pt; }\n";

#[rustfmt::skip]
fn sheet_0(b: &mut Builder<'_>) {
    b.rule(1, sel(vec![(None, compound(qel("plot", "plot"), &[], None, vec![], vec![]))]), vec![("palette", list(vec![val(rgba(31, 95, 168, 255)), val(rgba(192, 57, 43, 255)), val(rgba(46, 133, 64, 255)), val(rgba(125, 60, 152, 255))])), ("font-size", val(len(9.0, 0.0)))]);
    b.rule(2, sel(vec![(None, compound(qel("plot", "series"), &[], None, vec![], vec![]))]), vec![("stroke-width", val(len(1.0, 0.0))), ("line-join", kw("round"))]);
    b.rule(3, sel(vec![(None, compound(qel("plot", "plot"), &[], None, vec![], vec![])), (Some(Combinator::Descendant), compound(el("axis"), &[], None, vec![], vec![]))]), vec![("stroke", list(vec![val(len(0.6, 0.0)), val(rgba(26, 26, 26, 255))]))]);
    b.rule(4, sel(vec![(None, compound(qel("plot", "gridline"), &[], None, vec![], vec![]))]), vec![("display", val(eval::Value::None)), ("stroke", list(vec![val(len(0.3, 0.0)), val(rgba(176, 176, 176, 255))])), ("label-avoid", val(eval::Value::None))]);
    b.rule(5, sel(vec![(None, compound(qel("plot", "plot"), &[], None, vec![], vec![])), (Some(Combinator::Descendant), compound(el("grid-paper"), &[], None, vec![], vec![]))]), vec![("display", val(eval::Value::None))]);
    b.rule(6, sel(vec![(None, compound(qel("plot", "series"), &[], None, vec![], vec![])), (Some(Combinator::Child), compound(el("path"), &[], None, vec![], vec![]))]), vec![("symbol", val(eval::Value::None))]);
    b.rule(7, sel(vec![(None, compound(qel("plot", "errorbar"), &[], None, vec![], vec![]))]), vec![("stroke", list(vec![val(len(0.6, 0.0)), kw("solid")])), ("dash", kw("solid")), ("symbol", val(eval::Value::None)), ("head", kw("bar")), ("tail", kw("bar"))]);
    b.rule(8, sel(vec![(None, compound(qel("plot", "errorbar"), &[], None, vec![], vec![])), (Some(Combinator::Child), compound(el("path"), &["cut-tail"], None, vec![], vec![]))]), vec![("tail", val(eval::Value::None))]);
    b.rule(9, sel(vec![(None, compound(qel("plot", "errorbar"), &[], None, vec![], vec![])), (Some(Combinator::Child), compound(el("path"), &["cut-head"], None, vec![], vec![]))]), vec![("head", val(eval::Value::None))]);
    b.rule(10, sel(vec![(None, compound(qel("plot", "plot"), &[], None, vec![], vec![])), (Some(Combinator::Descendant), compound(el("label"), &["category"], None, vec![], vec![]))]), vec![("label-side", kw("below"))]);
    b.rule(11, sel(vec![(None, compound(qel("plot", "fit"), &[], None, vec![], vec![]))]), vec![("stroke", list(vec![val(len(0.8, 0.0)), kw("dashed")])), ("stroke-width", val(len(0.8, 0.0))), ("dash", kw("dashed")), ("symbol", val(eval::Value::None))]);
    b.rule(12, sel(vec![(None, compound(qel("plot", "legend"), &[], None, vec![], vec![]))]), vec![("stroke", list(vec![val(len(0.4, 0.0)), val(rgba(176, 176, 176, 255))])), ("fill", val(rgba(255, 255, 255, 255)))]);
    b.rule(13, sel(vec![(None, compound(qel("plot", "legend"), &[], None, vec![], vec![])), (Some(Combinator::Child), compound(el("group"), &[], None, vec![], vec![]))]), vec![("padding", list(vec![val(len(3.0, 0.0)), val(len(4.0, 0.0))]))]);
}

// The default stylesheet of the component `inputs`.
#[rustfmt::skip]
const TEXT_1: &str = "// The default look of the controls (SPEC §13.5): on a static target each\n// shows its caption, *Launch angle: 45°*, which needs no styling of its\n// own. `#inputs[..]` groups controls; it is a block like any other.\n";

#[rustfmt::skip]
fn sheet_1(_b: &mut Builder<'_>) {
}

// The default stylesheet of the component `multicol`.
#[rustfmt::skip]
const TEXT_2: &str = "// The multicol component's default stylesheet (SPEC §3.2, §13.2). Its\n// properties start at CSS multicol's initial values, so a column set opens\n// only where a project's stylesheet gives an element `columns: n`, and this\n// sheet sets nothing more. Every stylesheet of a project ranks above it\n// (SPEC §5.1).\n";

#[rustfmt::skip]
fn sheet_2(_b: &mut Builder<'_>) {
}

// The default stylesheet of the component `media`.
#[rustfmt::skip]
const TEXT_3: &str = "// The default look of an online video and of a camera's picture (SPEC\n// §13.10): as wide as its text, in the shape of most videos, a poster of another shape cut to it.\n// Without a poster each is a dark box with its description.\nvideo image, camera image { width: 100%; aspect-ratio: 16/9; object-fit: cover; }\nvideo image > placeholder, camera image > placeholder {\n  aspect-ratio: 16/9; border: none; background: #202428; color: #ffffff;\n}\n";

#[rustfmt::skip]
fn sheet_3(b: &mut Builder<'_>) {
    b.rule(1, sel(vec![(None, compound(qel("media", "video"), &[], None, vec![], vec![])), (Some(Combinator::Descendant), compound(el("image"), &[], None, vec![], vec![]))]), vec![("width", val(ratio(1.0))), ("aspect-ratio", val(float(1.7777777777777777))), ("object-fit", kw("cover"))]);
    b.rule(1, sel(vec![(None, compound(qel("media", "camera"), &[], None, vec![], vec![])), (Some(Combinator::Descendant), compound(el("image"), &[], None, vec![], vec![]))]), vec![("width", val(ratio(1.0))), ("aspect-ratio", val(float(1.7777777777777777))), ("object-fit", kw("cover"))]);
    b.rule(2, sel(vec![(None, compound(qel("media", "video"), &[], None, vec![], vec![])), (Some(Combinator::Descendant), compound(el("image"), &[], None, vec![], vec![])), (Some(Combinator::Child), compound(part("placeholder"), &[], None, vec![], vec![]))]), vec![("aspect-ratio", val(float(1.7777777777777777))), ("border", val(eval::Value::None)), ("background", val(rgba(32, 36, 40, 255))), ("color", val(rgba(255, 255, 255, 255)))]);
    b.rule(2, sel(vec![(None, compound(qel("media", "camera"), &[], None, vec![], vec![])), (Some(Combinator::Descendant), compound(el("image"), &[], None, vec![], vec![])), (Some(Combinator::Child), compound(part("placeholder"), &[], None, vec![], vec![]))]), vec![("aspect-ratio", val(float(1.7777777777777777))), ("border", val(eval::Value::None)), ("background", val(rgba(32, 36, 40, 255))), ("color", val(rgba(255, 255, 255, 255)))]);
}

// The default stylesheet of the component `draw3d`.
#[rustfmt::skip]
const TEXT_4: &str = "// The default look of drawings in three dimensions (SPEC §13.11): lines in\n// ink, bodies in a light grey-blue that hides what is behind them, faces in\n// one that is seen through. A line's hidden part, where it is drawn, is\n// thinner and dashed. A vector seen end on is a circle with a dot where it\n// points at the reader, and with a cross where it points away.\ndraw3d { font-size: 9pt; }\nvector { stroke-width: 1.1pt; head: stealth; end-on: sign; symbol-size: 9pt; }\ncurve  { stroke-width: 0.8pt; line-join: round; }\naxes   { stroke: 0.6pt #1a1a1a; head: stealth; head-size: 5pt; }\nspot   { symbol: circle 3pt; }\ncuboid, sphere, cylinder, cone {\n  fill: #c9d6e6;\n  stroke: 0.7pt #1a1a1a;\n  line-cap: round;\n  line-join: round;\n}\nface    { fill: #7fa6d080; stroke: 0.6pt #1a1a1a; line-cap: round; line-join: round; }\nsurface { fill: #a9c4e4; stroke: 0.25pt #40566e; line-cap: round; line-join: round; }\ndraw3d path.towards { symbol: circled-dot; }\ndraw3d path.away { symbol: circled-cross; }\ndraw3d path.hidden { stroke-width: 0.5pt; dash: 2pt 1.5pt; line-cap: butt; }\n";

#[rustfmt::skip]
fn sheet_4(b: &mut Builder<'_>) {
    b.rule(1, sel(vec![(None, compound(qel("draw3d", "draw3d"), &[], None, vec![], vec![]))]), vec![("font-size", val(len(9.0, 0.0)))]);
    b.rule(2, sel(vec![(None, compound(qel("draw3d", "vector"), &[], None, vec![], vec![]))]), vec![("stroke-width", val(len(1.1, 0.0))), ("head", kw("stealth")), ("draw3d.end-on", kw("sign")), ("symbol-size", val(len(9.0, 0.0)))]);
    b.rule(3, sel(vec![(None, compound(qel("draw3d", "curve"), &[], None, vec![], vec![]))]), vec![("stroke-width", val(len(0.8, 0.0))), ("line-join", kw("round"))]);
    b.rule(4, sel(vec![(None, compound(qel("draw3d", "axes"), &[], None, vec![], vec![]))]), vec![("stroke", list(vec![val(len(0.6, 0.0)), val(rgba(26, 26, 26, 255))])), ("head", kw("stealth")), ("head-size", val(len(5.0, 0.0)))]);
    b.rule(5, sel(vec![(None, compound(qel("draw3d", "spot"), &[], None, vec![], vec![]))]), vec![("symbol", list(vec![kw("circle"), val(len(3.0, 0.0))]))]);
    b.rule(6, sel(vec![(None, compound(qel("draw3d", "cuboid"), &[], None, vec![], vec![]))]), vec![("fill", val(rgba(201, 214, 230, 255))), ("stroke", list(vec![val(len(0.7, 0.0)), val(rgba(26, 26, 26, 255))])), ("line-cap", kw("round")), ("line-join", kw("round"))]);
    b.rule(6, sel(vec![(None, compound(qel("draw3d", "sphere"), &[], None, vec![], vec![]))]), vec![("fill", val(rgba(201, 214, 230, 255))), ("stroke", list(vec![val(len(0.7, 0.0)), val(rgba(26, 26, 26, 255))])), ("line-cap", kw("round")), ("line-join", kw("round"))]);
    b.rule(6, sel(vec![(None, compound(qel("draw3d", "cylinder"), &[], None, vec![], vec![]))]), vec![("fill", val(rgba(201, 214, 230, 255))), ("stroke", list(vec![val(len(0.7, 0.0)), val(rgba(26, 26, 26, 255))])), ("line-cap", kw("round")), ("line-join", kw("round"))]);
    b.rule(6, sel(vec![(None, compound(qel("draw3d", "cone"), &[], None, vec![], vec![]))]), vec![("fill", val(rgba(201, 214, 230, 255))), ("stroke", list(vec![val(len(0.7, 0.0)), val(rgba(26, 26, 26, 255))])), ("line-cap", kw("round")), ("line-join", kw("round"))]);
    b.rule(7, sel(vec![(None, compound(qel("draw3d", "face"), &[], None, vec![], vec![]))]), vec![("fill", val(rgba(127, 166, 208, 128))), ("stroke", list(vec![val(len(0.6, 0.0)), val(rgba(26, 26, 26, 255))])), ("line-cap", kw("round")), ("line-join", kw("round"))]);
    b.rule(8, sel(vec![(None, compound(qel("draw3d", "surface"), &[], None, vec![], vec![]))]), vec![("fill", val(rgba(169, 196, 228, 255))), ("stroke", list(vec![val(len(0.25, 0.0)), val(rgba(64, 86, 110, 255))])), ("line-cap", kw("round")), ("line-join", kw("round"))]);
    b.rule(9, sel(vec![(None, compound(qel("draw3d", "draw3d"), &[], None, vec![], vec![])), (Some(Combinator::Descendant), compound(el("path"), &["towards"], None, vec![], vec![]))]), vec![("symbol", kw("circled-dot"))]);
    b.rule(10, sel(vec![(None, compound(qel("draw3d", "draw3d"), &[], None, vec![], vec![])), (Some(Combinator::Descendant), compound(el("path"), &["away"], None, vec![], vec![]))]), vec![("symbol", kw("circled-cross"))]);
    b.rule(11, sel(vec![(None, compound(qel("draw3d", "draw3d"), &[], None, vec![], vec![])), (Some(Combinator::Descendant), compound(el("path"), &["hidden"], None, vec![], vec![]))]), vec![("stroke-width", val(len(0.5, 0.0))), ("dash", list(vec![val(len(2.0, 0.0)), val(len(1.5, 0.0))])), ("line-cap", kw("butt"))]);
}
