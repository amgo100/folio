// The base stylesheet's rules (`base.fsty`), compiled: written by the
// test `base_rules` of `folio-core` (see `base.rs`), not by hand.
// `FOLIO_BLESS=1 cargo test -p folio-core --test it base_rules::` writes it
// again.

#![allow(clippy::all)]

use super::*;

pub(super) const ITEMS: u32 = 43;

#[rustfmt::skip]
pub(super) fn rules(b: &mut Builder<'_>) {
    b.rule(1, sel(vec![(None, compound(el("doc"), &[], None, vec![], vec![])), (Some(Combinator::Child), compound(part("title"), &[], None, vec![], vec![]))]), vec![("font-size", val(len(0.0, 1.6))), ("font-weight", kw("bold")), ("space-after", val(len(0.0, 1.0))), ("keep-with-next", val(eval::Value::Bool(true)))]);
    b.rule(2, sel(vec![(None, compound(el("heading"), &[], None, vec![], vec![]))]), vec![("font-weight", kw("bold")), ("space-before", val(len(0.0, 1.2))), ("space-after", val(len(0.0, 0.5))), ("keep-with-next", val(eval::Value::Bool(true))), ("grid-snap", kw("block"))]);
    b.rule(3, sel(vec![(None, compound(el("heading"), &[], None, vec![attr("level", Some((AttrOp::Eq, eval::Value::Int(1))))], vec![]))]), vec![("font-size", val(len(0.0, 1.4)))]);
    b.rule(4, sel(vec![(None, compound(el("heading"), &[], None, vec![attr("level", Some((AttrOp::Eq, eval::Value::Int(2))))], vec![]))]), vec![("font-size", val(len(0.0, 1.2)))]);
    b.rule(5, sel(vec![(None, compound(el("paragraph"), &[], None, vec![], vec![]))]), vec![("space-before", val(len(0.0, 0.5))), ("space-after", val(len(0.0, 0.5)))]);
    b.rule(6, sel(vec![(None, compound(el("list"), &[], None, vec![], vec![]))]), vec![("space-before", val(len(0.0, 0.5))), ("space-after", val(len(0.0, 0.5))), ("padding-start", val(len(0.0, 1.5)))]);
    b.rule(6, sel(vec![(None, compound(el("enum"), &[], None, vec![], vec![]))]), vec![("space-before", val(len(0.0, 0.5))), ("space-after", val(len(0.0, 0.5))), ("padding-start", val(len(0.0, 1.5)))]);
    b.rule(6, sel(vec![(None, compound(el("terms"), &[], None, vec![], vec![]))]), vec![("space-before", val(len(0.0, 0.5))), ("space-after", val(len(0.0, 0.5))), ("padding-start", val(len(0.0, 1.5)))]);
    b.rule(7, sel(vec![(None, compound(el("list-item"), &[], None, vec![], vec![])), (Some(Combinator::Child), compound(el("paragraph"), &[], None, vec![], vec![]))]), vec![("space-before", val(len(0.0, 0.2))), ("space-after", val(len(0.0, 0.2)))]);
    b.rule(7, sel(vec![(None, compound(el("enum-item"), &[], None, vec![], vec![])), (Some(Combinator::Child), compound(el("paragraph"), &[], None, vec![], vec![]))]), vec![("space-before", val(len(0.0, 0.2))), ("space-after", val(len(0.0, 0.2)))]);
    b.rule(7, sel(vec![(None, compound(el("terms-item"), &[], None, vec![], vec![])), (Some(Combinator::Child), compound(el("paragraph"), &[], None, vec![], vec![]))]), vec![("space-before", val(len(0.0, 0.2))), ("space-after", val(len(0.0, 0.2)))]);
    b.rule(8, sel(vec![(None, compound(el("terms-item"), &[], None, vec![], vec![])), (Some(Combinator::Child), compound(part("term"), &[], None, vec![], vec![]))]), vec![("font-weight", kw("bold"))]);
    b.rule(9, sel(vec![(None, compound(el("math"), &[], None, vec![attr("block", Some((AttrOp::Eq, eval::Value::Bool(true))))], vec![]))]), vec![("space-before", val(eval::Value::Auto)), ("space-after", val(eval::Value::Auto))]);
    b.rule(10, sel(vec![(None, compound(el("list-item"), &[], None, vec![], vec![])), (Some(Combinator::Child), compound(el("math"), &[], None, vec![attr("block", Some((AttrOp::Eq, eval::Value::Bool(true))))], vec![]))]), vec![("space-before", val(len(0.0, 0.2))), ("space-after", val(len(0.0, 0.2)))]);
    b.rule(10, sel(vec![(None, compound(el("enum-item"), &[], None, vec![], vec![])), (Some(Combinator::Child), compound(el("math"), &[], None, vec![attr("block", Some((AttrOp::Eq, eval::Value::Bool(true))))], vec![]))]), vec![("space-before", val(len(0.0, 0.2))), ("space-after", val(len(0.0, 0.2)))]);
    b.rule(10, sel(vec![(None, compound(el("terms-item"), &[], None, vec![], vec![])), (Some(Combinator::Child), compound(el("math"), &[], None, vec![attr("block", Some((AttrOp::Eq, eval::Value::Bool(true))))], vec![]))]), vec![("space-before", val(len(0.0, 0.2))), ("space-after", val(len(0.0, 0.2)))]);
    b.rule(11, sel(vec![(None, compound(el("list-item"), &[], None, vec![], vec![]))]), vec![("marker", val(str("•")))]);
    b.rule(12, sel(vec![(None, compound(el("list"), &[], None, vec![], vec![])), (Some(Combinator::Descendant), compound(el("list"), &[], None, vec![], vec![])), (Some(Combinator::Descendant), compound(el("list-item"), &[], None, vec![], vec![]))]), vec![("marker", val(str("–")))]);
    b.rule(13, sel(vec![(None, compound(el("list"), &[], None, vec![], vec![])), (Some(Combinator::Descendant), compound(el("list"), &[], None, vec![], vec![])), (Some(Combinator::Descendant), compound(el("list"), &[], None, vec![], vec![])), (Some(Combinator::Descendant), compound(el("list-item"), &[], None, vec![], vec![]))]), vec![("marker", val(str("◦")))]);
    b.rule(14, sel(vec![(None, compound(el("enum"), &[], None, vec![], vec![]))]), vec![("numbering", val(str("1.")))]);
    b.rule(15, sel(vec![(None, compound(el("enum"), &[], None, vec![], vec![])), (Some(Combinator::Descendant), compound(el("enum"), &[], None, vec![], vec![]))]), vec![("numbering", val(str("(a)")))]);
    b.rule(16, sel(vec![(None, compound(el("enum"), &[], None, vec![], vec![])), (Some(Combinator::Descendant), compound(el("enum"), &[], None, vec![], vec![])), (Some(Combinator::Descendant), compound(el("enum"), &[], None, vec![], vec![]))]), vec![("numbering", val(str("(i)")))]);
    b.rule(17, sel(vec![(None, compound(el("list-item"), &[], None, vec![], vec![]))]), vec![("marker-position", kw("hanging"))]);
    b.rule(17, sel(vec![(None, compound(el("enum-item"), &[], None, vec![], vec![]))]), vec![("marker-position", kw("hanging"))]);
    b.rule(18, sel(vec![(None, compound(el("enum"), &[], None, vec![], vec![])), (Some(Combinator::Descendant), compound(el("enum"), &[], None, vec![], vec![])), (Some(Combinator::Descendant), compound(el("enum"), &[], None, vec![], vec![])), (Some(Combinator::Descendant), compound(el("enum-item"), &[], None, vec![], vec![]))]), vec![("marker-position", list(vec![kw("hanging"), val(len(0.0, 2.25))]))]);
    b.rule(19, sel(vec![(None, compound(el("figure"), &[], None, vec![], vec![]))]), vec![("space-before", val(len(0.0, 1.0))), ("space-after", val(len(0.0, 1.0))), ("align", kw("center")), ("placement", kw("here"))]);
    b.rule(20, sel(vec![(None, compound(el("figure"), &[], None, vec![attr("caption", None)], vec![]))]), vec![("keep-together", val(eval::Value::Bool(true)))]);
    b.rule(21, sel(vec![(None, compound(el("icon"), &[], None, vec![], vec![]))]), vec![("height", val(len(0.0, 1.0)))]);
    b.rule(22, sel(vec![(None, compound(el("image"), &[], None, vec![], vec![])), (Some(Combinator::Child), compound(part("placeholder"), &[], None, vec![], vec![]))]), vec![("border", list(vec![val(len(0.75, 0.0)), kw("dashed"), val(rgba(107, 107, 107, 255))])), ("padding", val(len(0.0, 0.6))), ("aspect-ratio", val(float(1.5))), ("color", val(rgba(77, 77, 77, 255))), ("font-size", val(len(0.0, 0.85))), ("font-weight", kw("normal")), ("font-style", kw("normal")), ("align", kw("center")), ("justify", val(eval::Value::Bool(false))), ("leading", val(len(0.0, 0.5))), ("indent", val(len(0.0, 0.0))), ("baseline-shift", val(len(0.0, 0.0)))]);
    b.rule(23, sel(vec![(None, compound(el("grid"), &[], None, vec![], vec![]))]), vec![("space-before", val(len(0.0, 1.0))), ("space-after", val(len(0.0, 1.0))), ("border-top", list(vec![val(len(0.8, 0.0)), kw("solid")])), ("border-bottom", list(vec![val(len(0.8, 0.0)), kw("solid")])), ("header-rule", list(vec![val(len(0.4, 0.0)), kw("solid")]))]);
    b.rule(24, sel(vec![(None, compound(el("cell"), &[], None, vec![], vec![]))]), vec![("padding", list(vec![val(len(0.0, 0.25)), val(len(0.0, 0.5))]))]);
    b.rule(25, sel(vec![(None, compound(part("header"), &[], None, vec![], vec![]))]), vec![("space-after", val(len(0.0, 0.4)))]);
    b.rule(26, sel(vec![(None, compound(part("badge"), &[], None, vec![], vec![]))]), vec![("font-size", val(len(0.0, 0.85))), ("padding", list(vec![val(len(0.0, 0.1)), val(len(0.0, 0.4))])), ("border", list(vec![val(len(0.5, 0.0)), kw("solid")]))]);
    b.rule(27, sel(vec![(None, compound(part("rule"), &[], None, vec![], vec![]))]), vec![("border-top", list(vec![val(len(0.5, 0.0)), kw("solid")])), ("space-before", val(len(0.0, 0.5))), ("space-after", val(len(0.0, 0.5)))]);
    b.rule(28, sel(vec![(None, compound(el("collected-entry"), &[], None, vec![], vec![]))]), vec![("space-before", val(len(0.0, 1.0))), ("space-after", val(len(0.0, 1.0)))]);
    b.rule(29, sel(vec![(None, compound(el("collected-entry"), &[], None, vec![], vec![])), (Some(Combinator::Descendant), compound(part("header"), &[], None, vec![], vec![]))]), vec![("font-weight", kw("bold")), ("keep-with-next", val(eval::Value::Bool(true))), ("space-after", val(len(0.0, 0.4)))]);
    b.rule(30, sel(vec![(None, compound(el("strong"), &[], None, vec![], vec![]))]), vec![("font-weight", kw("bold"))]);
    b.rule(31, sel(vec![(None, compound(el("emph"), &[], None, vec![], vec![]))]), vec![("font-style", kw("italic"))]);
    b.rule(32, sel(vec![(None, compound(el("raw"), &[], None, vec![], vec![]))]), vec![("font", list(vec![val(str("Source Code Pro")), val(str("New Computer Modern"))])), ("font-size", val(len(0.0, 0.9)))]);
    b.rule(33, sel(vec![(None, compound(el("footnote"), &[], None, vec![], vec![]))]), vec![("numbering", val(str("1"))), ("font-size", val(len(0.0, 0.7))), ("baseline-shift", val(len(0.0, 0.35))), ("font-weight", kw("normal")), ("font-style", kw("normal")), ("space-before", val(len(0.0, 0.4))), ("docx-note", kw("footnote"))]);
    b.rule(34, sel(vec![(None, compound(el("footnote"), &[], None, vec![], vec![])), (Some(Combinator::Child), compound(el("paragraph"), &[], None, vec![], vec![]))]), vec![("font-size", val(len(0.0, 1.143))), ("baseline-shift", val(len(0.0, 0.0)))]);
    b.rule(34, sel(vec![(None, compound(el("footnote"), &[], None, vec![], vec![])), (Some(Combinator::Child), compound(el("section"), &[], None, vec![], vec![]))]), vec![("font-size", val(len(0.0, 1.143))), ("baseline-shift", val(len(0.0, 0.0)))]);
    b.rule(34, sel(vec![(None, compound(el("footnote"), &[], None, vec![], vec![])), (Some(Combinator::Child), compound(el("list"), &[], None, vec![], vec![]))]), vec![("font-size", val(len(0.0, 1.143))), ("baseline-shift", val(len(0.0, 0.0)))]);
    b.rule(34, sel(vec![(None, compound(el("footnote"), &[], None, vec![], vec![])), (Some(Combinator::Child), compound(el("enum"), &[], None, vec![], vec![]))]), vec![("font-size", val(len(0.0, 1.143))), ("baseline-shift", val(len(0.0, 0.0)))]);
    b.rule(34, sel(vec![(None, compound(el("footnote"), &[], None, vec![], vec![])), (Some(Combinator::Child), compound(el("terms"), &[], None, vec![], vec![]))]), vec![("font-size", val(len(0.0, 1.143))), ("baseline-shift", val(len(0.0, 0.0)))]);
    b.rule(34, sel(vec![(None, compound(el("footnote"), &[], None, vec![], vec![])), (Some(Combinator::Child), compound(el("figure"), &[], None, vec![], vec![]))]), vec![("font-size", val(len(0.0, 1.143))), ("baseline-shift", val(len(0.0, 0.0)))]);
    b.rule(35, sel(vec![(None, compound(el("footnote"), &[], None, vec![], vec![])), (Some(Combinator::Descendant), compound(el("paragraph"), &[], None, vec![], vec![]))]), vec![("leading", val(len(0.0, 0.65))), ("space-before", val(len(0.0, 0.0))), ("space-after", val(len(0.0, 0.0)))]);
    b.rule(36, sel(vec![(None, compound(el("footnote"), &[], None, vec![], vec![])), (Some(Combinator::Descendant), compound(el("math"), &[], None, vec![attr("block", Some((AttrOp::Eq, eval::Value::Bool(true))))], vec![]))]), vec![("space-before", val(len(0.0, 0.0))), ("space-after", val(len(0.0, 0.0)))]);
    b.rule(36, sel(vec![(None, compound(el("sidenote"), &[], None, vec![], vec![])), (Some(Combinator::Descendant), compound(el("math"), &[], None, vec![attr("block", Some((AttrOp::Eq, eval::Value::Bool(true))))], vec![]))]), vec![("space-before", val(len(0.0, 0.0))), ("space-after", val(len(0.0, 0.0)))]);
    b.rule(36, sel(vec![(None, compound(el("marginfigure"), &[], None, vec![], vec![])), (Some(Combinator::Descendant), compound(el("math"), &[], None, vec![attr("block", Some((AttrOp::Eq, eval::Value::Bool(true))))], vec![]))]), vec![("space-before", val(len(0.0, 0.0))), ("space-after", val(len(0.0, 0.0)))]);
    b.rule(37, sel(vec![(None, compound(el("sidenote"), &[], None, vec![], vec![]))]), vec![("font-size", val(len(0.0, 0.8))), ("font-weight", kw("normal")), ("font-style", kw("normal")), ("space-before", val(len(0.0, 0.4)))]);
    b.rule(38, sel(vec![(None, compound(el("sidenote"), &[], None, vec![], vec![])), (Some(Combinator::Descendant), compound(el("paragraph"), &[], None, vec![], vec![]))]), vec![("leading", val(len(0.0, 0.65))), ("space-before", val(len(0.0, 0.0))), ("space-after", val(len(0.0, 0.0))), ("justify", val(eval::Value::Bool(false)))]);
    b.rule(39, sel(vec![(None, compound(el("marginfigure"), &[], None, vec![], vec![]))]), vec![("font-size", val(len(0.0, 0.8))), ("space-before", val(len(0.0, 0.4)))]);
    b.rule(40, sel(vec![(None, compound(el("marginfigure"), &[], None, vec![], vec![])), (Some(Combinator::Descendant), compound(el("paragraph"), &[], None, vec![], vec![]))]), vec![("leading", val(len(0.0, 0.65))), ("space-before", val(len(0.0, 0.0))), ("space-after", val(len(0.0, 0.0))), ("justify", val(eval::Value::Bool(false)))]);
    b.rule(41, sel(vec![(None, compound(el("axis"), &[], None, vec![], vec![])), (Some(Combinator::Child), compound(part("minor-tick"), &[], None, vec![], vec![]))]), vec![("display", val(eval::Value::None)), ("tick-length", val(len(1.0, 0.0)))]);
    b.rule(42, sel(vec![(None, compound(el("grid-paper"), &[], None, vec![], vec![]))]), vec![("stroke", list(vec![val(len(0.3, 0.0)), val(rgba(176, 176, 176, 255))])), ("label-avoid", val(eval::Value::None))]);
    b.rule(43, sel(vec![(None, compound(el("slide"), &[], None, vec![], vec![]))]), vec![("break-before", kw("page"))]);
}
