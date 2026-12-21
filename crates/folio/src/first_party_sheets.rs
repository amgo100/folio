// The default stylesheets of the first-party components, compiled:
// written by the test `component_rules` of `folio-core` (see its
// `style/base.rs`), not by hand, and handed to the core when the
// components are registered. `FOLIO_BLESS=1 cargo test -p folio-core
// --test it component_rules::` writes it again.

#![allow(clippy::all)]

use folio_core::style::precompiled::*;

#[rustfmt::skip]
pub(crate) const SHEETS: &[Precompiled] = &[
    Precompiled { component: "plot", text: TEXT_0, items: 12, rules: sheet_0 },
    Precompiled { component: "timer", text: TEXT_1, items: 9, rules: sheet_1 },
    Precompiled { component: "inputs", text: TEXT_2, items: 0, rules: sheet_2 },
    Precompiled { component: "multicol", text: TEXT_3, items: 0, rules: sheet_3 },
];

// The default stylesheet of the component `plot`.
#[rustfmt::skip]
const TEXT_0: &str = "// The default look of plots (SPEC §13.3): series in a palette of colours\n// that print apart in greyscale too, axes in ink, gridlines (graph paper)\n// left out until a rule shows them.\nplot     { palette: #1f5fa8, #c0392b, #2e8540, #7d3c98; font-size: 9pt; }\nseries   { stroke-width: 1pt; line-join: round; }\nplot axis { stroke: 0.6pt #1a1a1a; }\ngridline { display: none; stroke: 0.3pt #b0b0b0; }\n// A data series' points carry its symbols (`series.measured point`), so its\n// line marks none of its own. Error bars are lines of their own, with a bar\n// at each end, in the series' colour: solid and drawn even where the series\n// has no line (`stroke: none`).\nseries > path { symbol: none; }\nerrorbar { stroke: 0.6pt solid; dash: solid; symbol: none; head: bar; tail: bar; }\n// An end of an error bar that the plot's edge cuts off is no end of the\n// error, so it has no bar.\nerrorbar > path.cut-tail { tail: none; }\nerrorbar > path.cut-head { head: none; }\n// The names of an axis of categories stand below their places.\nplot label.category { label-side: below; }\n// A fit's curve is dashed and drawn even where its series has no line.\nfit { stroke: 0.8pt dashed; stroke-width: 0.8pt; dash: dashed; symbol: none; }\n// A legend lists the series and fits that have a `name`, framed in a\n// light line on white, so that it stands clear of the gridlines behind it.\nlegend { stroke: 0.4pt #b0b0b0; fill: #ffffff; }\nlegend > group { padding: 3pt 4pt; }\n";

#[rustfmt::skip]
fn sheet_0(b: &mut Builder<'_>) {
    b.rule(1, sel(vec![(None, compound(qel("plot", "plot"), &[], None, vec![], vec![]))]), vec![("palette", list(vec![val(rgba(31, 95, 168, 255)), val(rgba(192, 57, 43, 255)), val(rgba(46, 133, 64, 255)), val(rgba(125, 60, 152, 255))])), ("font-size", val(len(9.0, 0.0)))]);
    b.rule(2, sel(vec![(None, compound(qel("plot", "series"), &[], None, vec![], vec![]))]), vec![("stroke-width", val(len(1.0, 0.0))), ("line-join", kw("round"))]);
    b.rule(3, sel(vec![(None, compound(qel("plot", "plot"), &[], None, vec![], vec![])), (Some(Combinator::Descendant), compound(el("axis"), &[], None, vec![], vec![]))]), vec![("stroke", list(vec![val(len(0.6, 0.0)), val(rgba(26, 26, 26, 255))]))]);
    b.rule(4, sel(vec![(None, compound(qel("plot", "gridline"), &[], None, vec![], vec![]))]), vec![("display", val(eval::Value::None)), ("stroke", list(vec![val(len(0.3, 0.0)), val(rgba(176, 176, 176, 255))]))]);
    b.rule(5, sel(vec![(None, compound(qel("plot", "series"), &[], None, vec![], vec![])), (Some(Combinator::Child), compound(el("path"), &[], None, vec![], vec![]))]), vec![("symbol", val(eval::Value::None))]);
    b.rule(6, sel(vec![(None, compound(qel("plot", "errorbar"), &[], None, vec![], vec![]))]), vec![("stroke", list(vec![val(len(0.6, 0.0)), kw("solid")])), ("dash", kw("solid")), ("symbol", val(eval::Value::None)), ("head", kw("bar")), ("tail", kw("bar"))]);
    b.rule(7, sel(vec![(None, compound(qel("plot", "errorbar"), &[], None, vec![], vec![])), (Some(Combinator::Child), compound(el("path"), &["cut-tail"], None, vec![], vec![]))]), vec![("tail", val(eval::Value::None))]);
    b.rule(8, sel(vec![(None, compound(qel("plot", "errorbar"), &[], None, vec![], vec![])), (Some(Combinator::Child), compound(el("path"), &["cut-head"], None, vec![], vec![]))]), vec![("head", val(eval::Value::None))]);
    b.rule(9, sel(vec![(None, compound(qel("plot", "plot"), &[], None, vec![], vec![])), (Some(Combinator::Descendant), compound(el("label"), &["category"], None, vec![], vec![]))]), vec![("label-side", kw("below"))]);
    b.rule(10, sel(vec![(None, compound(qel("plot", "fit"), &[], None, vec![], vec![]))]), vec![("stroke", list(vec![val(len(0.8, 0.0)), kw("dashed")])), ("stroke-width", val(len(0.8, 0.0))), ("dash", kw("dashed")), ("symbol", val(eval::Value::None))]);
    b.rule(11, sel(vec![(None, compound(qel("plot", "legend"), &[], None, vec![], vec![]))]), vec![("stroke", list(vec![val(len(0.4, 0.0)), val(rgba(176, 176, 176, 255))])), ("fill", val(rgba(255, 255, 255, 255)))]);
    b.rule(12, sel(vec![(None, compound(qel("plot", "legend"), &[], None, vec![], vec![])), (Some(Combinator::Child), compound(el("group"), &[], None, vec![], vec![]))]), vec![("padding", list(vec![val(len(3.0, 0.0)), val(len(4.0, 0.0))]))]);
}

// The default stylesheet of the component `timer`.
#[rustfmt::skip]
const TEXT_1: &str = "// The countdown's default look (SPEC §13.4): figures of one width, so\n// that the reserved box measured at its longest time covers every value.\ncountdown { font: \"Source Code Pro\", \"New Computer Modern\"; }\n// A timer (SPEC §13.4): a panel as wide as its face, a ring that empties\n// round the figures and turns to ink in the last minute.\ntimer { align: center; }\ntimer-panel { width: fit-content; align: center; padding: 1em; }\ntimer-face { width: 7.8em; align: center; }\ntimer-track { stroke: 0.4em #dddddd; }\ntimer-arc { stroke: 0.4em #1f5fa8; }\ntimer-arc:warning { stroke-color: #1a1a1a; }\ntimer-figures { font-size: 2.1em; }\n// What comes after stands below the panel all along, so that nothing moves\n// when the time is up.\ntimer-after { width: fit-content; align: center; space-before: 0.6em; }\n";

#[rustfmt::skip]
fn sheet_1(b: &mut Builder<'_>) {
    b.rule(1, sel(vec![(None, compound(qel("timer", "countdown"), &[], None, vec![], vec![]))]), vec![("font", list(vec![val(str("Source Code Pro")), val(str("New Computer Modern"))]))]);
    b.rule(2, sel(vec![(None, compound(qel("timer", "timer"), &[], None, vec![], vec![]))]), vec![("align", kw("center"))]);
    b.rule(3, sel(vec![(None, compound(qel("timer", "timer-panel"), &[], None, vec![], vec![]))]), vec![("width", kw("fit-content")), ("align", kw("center")), ("padding", val(len(0.0, 1.0)))]);
    b.rule(4, sel(vec![(None, compound(qel("timer", "timer-face"), &[], None, vec![], vec![]))]), vec![("width", val(len(0.0, 7.8))), ("align", kw("center"))]);
    b.rule(5, sel(vec![(None, compound(qel("timer", "timer-track"), &[], None, vec![], vec![]))]), vec![("stroke", list(vec![val(len(0.0, 0.4)), val(rgba(221, 221, 221, 255))]))]);
    b.rule(6, sel(vec![(None, compound(qel("timer", "timer-arc"), &[], None, vec![], vec![]))]), vec![("stroke", list(vec![val(len(0.0, 0.4)), val(rgba(31, 95, 168, 255))]))]);
    b.rule(8, sel(vec![(None, compound(qel("timer", "timer-figures"), &[], None, vec![], vec![]))]), vec![("font-size", val(len(0.0, 2.1)))]);
    b.rule(9, sel(vec![(None, compound(qel("timer", "timer-after"), &[], None, vec![], vec![]))]), vec![("width", kw("fit-content")), ("align", kw("center")), ("space-before", val(len(0.0, 0.6)))]);
    b.state_rule_in(&[], 7, sel(vec![(None, compound(qel("timer", "timer-arc"), &[], None, vec![], vec![]))]), &["warning"], vec![("stroke-color", val(rgba(26, 26, 26, 255)))]);
}

// The default stylesheet of the component `inputs`.
#[rustfmt::skip]
const TEXT_2: &str = "// The default look of the controls (SPEC §13.5): on a static target each\n// shows its caption, *Launch angle: 45°*, which needs no styling of its\n// own. `#inputs[..]` groups controls; it is a block like any other.\n";

#[rustfmt::skip]
fn sheet_2(_b: &mut Builder<'_>) {
}

// The default stylesheet of the component `multicol`.
#[rustfmt::skip]
const TEXT_3: &str = "// The multicol component's default stylesheet (SPEC §3.2, §13.2). Its\n// properties start at CSS multicol's initial values, so a column set opens\n// only where a project's stylesheet gives an element `columns: n`, and this\n// sheet sets nothing more. Every stylesheet of a project ranks above it\n// (SPEC §5.1).\n";

#[rustfmt::skip]
fn sheet_3(_b: &mut Builder<'_>) {
}
