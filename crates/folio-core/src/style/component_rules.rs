// The default stylesheets of the first-party components, compiled:
// written by the test `component_rules` of `folio-core` (see `base.rs`),
// not by hand. `FOLIO_BLESS=1 cargo test -p folio-core --test
// component_rules` writes it again.

#![allow(clippy::all)]

use super::*;

#[rustfmt::skip]
pub(super) const SHEETS: &[Precompiled] = &[
    Precompiled { component: "exam", text: TEXT_0, items: 65, rules: sheet_0 },
    Precompiled { component: "plot", text: TEXT_1, items: 4, rules: sheet_1 },
    Precompiled { component: "timer", text: TEXT_2, items: 1, rules: sheet_2 },
    Precompiled { component: "inputs", text: TEXT_3, items: 0, rules: sheet_3 },
];

// The default stylesheet of the component `exam`.
#[rustfmt::skip]
const TEXT_0: &str = "// The exam component's default stylesheet (SPEC §3.2, §13.1): the look of\n// a question paper, and of its mark scheme in the variant `markscheme`.\n// Every stylesheet of a project ranks above it (SPEC §5.1).\n\n// Questions count through the paper and parts within their question or\n// part (SPEC §4.5): 1, (a), (i), (ii), (b).\nquestion { numbering: \"1\"; space-before: 1.5em; space-after: 0.5em; }\npart { numbering: \"(a)\"; space-before: 0.5em; space-after: 0.5em; }\npart part { numbering: \"(i)\"; }\n// A question sets a running mark (SPEC §7.8), its number, which\n// `continuation-note()` prints.\nquestion { running-mark: true; }\n\n// A question's and a part's number stand beside their text, in the grid\n// their template makes inside a stack (a table in the question is a grid\n// of its own, which these rules leave alone).\nquestion > stack, part > stack { space-before: 0pt; space-after: 0pt; }\nquestion > stack > grid, part > stack > grid {\n  space-before: 0pt; space-after: 0pt; border-top: none; border-bottom: none;\n  row-breakable: true;\n}\nquestion > stack > grid > cell, part > stack > grid > cell { padding: 0pt; }\n// A part's marks stand at the right margin, level with the end of its\n// text and clear of it, or on a line of their own below a full last line\n// (D-609-1): its trailer.\npart { trailer: align-end(\"[\" field(marks) \"]\") if field(marks); }\nquestion > box { align: end; space-before: 0.5em; }\n// A question's figures stay with it, where they are written, rather than\n// float to the top or foot of a page (SPEC §7.5, D-80-1).\nquestion figure { placement: here; }\n\n// Answers are answer space in the paper; mark codes and notes for the\n// marker are left out (SPEC §6.2, §6.3).\nanswer { display: answer-space; space-before: 0.5em; space-after: 0.5em; }\nmark { display: none; }\nmarkscheme-note { display: none; }\n\n// The mark scheme shows them.\n@variant markscheme {\n  // On slides, each answer appears on a step of its own, in order, the\n  // question and its parts shown from the first (SPEC §13.1, D-103-1):\n  // a step only a deck has, and only where answers are shown.\n  answer { display: block; template: markscheme-box; step: next; }\n  mark { display: inline; template: badge; }\n  markscheme-note { display: block; font-style: italic; }\n}\nanswer > box { border: 0.5pt solid; padding: 0.4em 0.6em; }\n\n// On slides a question, a part and an answer are their own text, set as\n// the slide's paragraphs without the grids and box of their templates: the\n// component maps them to PowerPoint itself (SPEC §13.1). A question's\n// number and total are the slide's title, a part's marks stand after its\n// text, a mark code is bold text after the line it marks, and notes for\n// the marker are the speaker notes (D-103-2).\n@target pptx {\n  question { template: slide; }\n  question > stack > box { slide-role: title; }\n  part, answer { template: none; }\n  mark { template: code; }\n  markscheme-note { slide-role: notes; }\n}\n\n// The mark scheme's table (`template: markscheme-table`): a row for each\n// question and part, ruled between rows, in four columns: number, answer,\n// notes for the marker and marks.\nquestion > stack > stack, part > stack > stack { space-before: 0pt; space-after: 0pt; }\nquestion > stack > stack > grid, part > stack > stack > grid {\n  space-before: 0pt; space-after: 0pt; border-top: none; border-bottom: 0.4pt solid;\n  row-breakable: true;\n}\n\n// `#answer(lines: n)` sets `rule-lines: n` (SPEC §6.3), for n up to the\n// component's limit; the mark scheme shows the answer instead.\nanswer[lines=1] { rule-lines: 1; }\nanswer[lines=2] { rule-lines: 2; }\nanswer[lines=3] { rule-lines: 3; }\nanswer[lines=4] { rule-lines: 4; }\nanswer[lines=5] { rule-lines: 5; }\nanswer[lines=6] { rule-lines: 6; }\nanswer[lines=7] { rule-lines: 7; }\nanswer[lines=8] { rule-lines: 8; }\nanswer[lines=9] { rule-lines: 9; }\nanswer[lines=10] { rule-lines: 10; }\nanswer[lines=11] { rule-lines: 11; }\nanswer[lines=12] { rule-lines: 12; }\nanswer[lines=13] { rule-lines: 13; }\nanswer[lines=14] { rule-lines: 14; }\nanswer[lines=15] { rule-lines: 15; }\nanswer[lines=16] { rule-lines: 16; }\nanswer[lines=17] { rule-lines: 17; }\nanswer[lines=18] { rule-lines: 18; }\nanswer[lines=19] { rule-lines: 19; }\nanswer[lines=20] { rule-lines: 20; }\nanswer[lines=21] { rule-lines: 21; }\nanswer[lines=22] { rule-lines: 22; }\nanswer[lines=23] { rule-lines: 23; }\nanswer[lines=24] { rule-lines: 24; }\nanswer[lines=25] { rule-lines: 25; }\nanswer[lines=26] { rule-lines: 26; }\nanswer[lines=27] { rule-lines: 27; }\nanswer[lines=28] { rule-lines: 28; }\nanswer[lines=29] { rule-lines: 29; }\nanswer[lines=30] { rule-lines: 30; }\nanswer[lines=31] { rule-lines: 31; }\nanswer[lines=32] { rule-lines: 32; }\nanswer[lines=33] { rule-lines: 33; }\nanswer[lines=34] { rule-lines: 34; }\nanswer[lines=35] { rule-lines: 35; }\nanswer[lines=36] { rule-lines: 36; }\nanswer[lines=37] { rule-lines: 37; }\nanswer[lines=38] { rule-lines: 38; }\nanswer[lines=39] { rule-lines: 39; }\nanswer[lines=40] { rule-lines: 40; }\n@variant markscheme { answer[lines] { rule-lines: none; } }\n";

#[rustfmt::skip]
fn sheet_0(b: &mut Builder<'_>) {
    b.rule(1, sel(vec![(None, compound(qel("exam", "question"), &[], None, vec![], vec![]))]), vec![("numbering", val(str("1"))), ("space-before", val(len(0.0, 1.5))), ("space-after", val(len(0.0, 0.5)))]);
    b.rule(2, sel(vec![(None, compound(qel("exam", "part"), &[], None, vec![], vec![]))]), vec![("numbering", val(str("(a)"))), ("space-before", val(len(0.0, 0.5))), ("space-after", val(len(0.0, 0.5)))]);
    b.rule(3, sel(vec![(None, compound(qel("exam", "part"), &[], None, vec![], vec![])), (Some(Combinator::Descendant), compound(qel("exam", "part"), &[], None, vec![], vec![]))]), vec![("numbering", val(str("(i)")))]);
    b.rule(4, sel(vec![(None, compound(qel("exam", "question"), &[], None, vec![], vec![]))]), vec![("running-mark", val(eval::Value::Bool(true)))]);
    b.rule(5, sel(vec![(None, compound(qel("exam", "question"), &[], None, vec![], vec![])), (Some(Combinator::Child), compound(part("stack"), &[], None, vec![], vec![]))]), vec![("space-before", val(len(0.0, 0.0))), ("space-after", val(len(0.0, 0.0)))]);
    b.rule(5, sel(vec![(None, compound(qel("exam", "part"), &[], None, vec![], vec![])), (Some(Combinator::Child), compound(part("stack"), &[], None, vec![], vec![]))]), vec![("space-before", val(len(0.0, 0.0))), ("space-after", val(len(0.0, 0.0)))]);
    b.rule(6, sel(vec![(None, compound(qel("exam", "question"), &[], None, vec![], vec![])), (Some(Combinator::Child), compound(part("stack"), &[], None, vec![], vec![])), (Some(Combinator::Child), compound(el("grid"), &[], None, vec![], vec![]))]), vec![("space-before", val(len(0.0, 0.0))), ("space-after", val(len(0.0, 0.0))), ("border-top", val(eval::Value::None)), ("border-bottom", val(eval::Value::None)), ("row-breakable", val(eval::Value::Bool(true)))]);
    b.rule(6, sel(vec![(None, compound(qel("exam", "part"), &[], None, vec![], vec![])), (Some(Combinator::Child), compound(part("stack"), &[], None, vec![], vec![])), (Some(Combinator::Child), compound(el("grid"), &[], None, vec![], vec![]))]), vec![("space-before", val(len(0.0, 0.0))), ("space-after", val(len(0.0, 0.0))), ("border-top", val(eval::Value::None)), ("border-bottom", val(eval::Value::None)), ("row-breakable", val(eval::Value::Bool(true)))]);
    b.rule(7, sel(vec![(None, compound(qel("exam", "question"), &[], None, vec![], vec![])), (Some(Combinator::Child), compound(part("stack"), &[], None, vec![], vec![])), (Some(Combinator::Child), compound(el("grid"), &[], None, vec![], vec![])), (Some(Combinator::Child), compound(el("cell"), &[], None, vec![], vec![]))]), vec![("padding", val(len(0.0, 0.0)))]);
    b.rule(7, sel(vec![(None, compound(qel("exam", "part"), &[], None, vec![], vec![])), (Some(Combinator::Child), compound(part("stack"), &[], None, vec![], vec![])), (Some(Combinator::Child), compound(el("grid"), &[], None, vec![], vec![])), (Some(Combinator::Child), compound(el("cell"), &[], None, vec![], vec![]))]), vec![("padding", val(len(0.0, 0.0)))]);
    b.rule_with_templates(&[], 8, sel(vec![(None, compound(qel("exam", "part"), &[], None, vec![], vec![]))]), vec![], vec![("trailer", "trailer: align-end(\"[\" field(marks) \"]\") if field(marks);")]);
    b.rule(9, sel(vec![(None, compound(qel("exam", "question"), &[], None, vec![], vec![])), (Some(Combinator::Child), compound(part("box"), &[], None, vec![], vec![]))]), vec![("align", kw("end")), ("space-before", val(len(0.0, 0.5)))]);
    b.rule(10, sel(vec![(None, compound(qel("exam", "question"), &[], None, vec![], vec![])), (Some(Combinator::Descendant), compound(el("figure"), &[], None, vec![], vec![]))]), vec![("placement", kw("here"))]);
    b.rule(11, sel(vec![(None, compound(qel("exam", "answer"), &[], None, vec![], vec![]))]), vec![("display", kw("answer-space")), ("space-before", val(len(0.0, 0.5))), ("space-after", val(len(0.0, 0.5)))]);
    b.rule(12, sel(vec![(None, compound(qel("exam", "mark"), &[], None, vec![], vec![]))]), vec![("display", val(eval::Value::None))]);
    b.rule(13, sel(vec![(None, compound(qel("exam", "markscheme-note"), &[], None, vec![], vec![]))]), vec![("display", val(eval::Value::None))]);
    b.rule_in(&[("variant", &["markscheme"])], 14, sel(vec![(None, compound(qel("exam", "answer"), &[], None, vec![], vec![]))]), vec![("display", kw("block")), ("template", kw("markscheme-box")), ("step", kw("next"))]);
    b.rule_in(&[("variant", &["markscheme"])], 15, sel(vec![(None, compound(qel("exam", "mark"), &[], None, vec![], vec![]))]), vec![("display", kw("inline")), ("template", kw("badge"))]);
    b.rule_in(&[("variant", &["markscheme"])], 16, sel(vec![(None, compound(qel("exam", "markscheme-note"), &[], None, vec![], vec![]))]), vec![("display", kw("block")), ("font-style", kw("italic"))]);
    b.rule(17, sel(vec![(None, compound(qel("exam", "answer"), &[], None, vec![], vec![])), (Some(Combinator::Child), compound(part("box"), &[], None, vec![], vec![]))]), vec![("border", list(vec![val(len(0.5, 0.0)), kw("solid")])), ("padding", list(vec![val(len(0.0, 0.4)), val(len(0.0, 0.6))]))]);
    b.rule_in(&[("target", &["pptx"])], 18, sel(vec![(None, compound(qel("exam", "question"), &[], None, vec![], vec![]))]), vec![("template", kw("slide"))]);
    b.rule_in(&[("target", &["pptx"])], 19, sel(vec![(None, compound(qel("exam", "question"), &[], None, vec![], vec![])), (Some(Combinator::Child), compound(part("stack"), &[], None, vec![], vec![])), (Some(Combinator::Child), compound(part("box"), &[], None, vec![], vec![]))]), vec![("slide-role", kw("title"))]);
    b.rule_in(&[("target", &["pptx"])], 20, sel(vec![(None, compound(qel("exam", "part"), &[], None, vec![], vec![]))]), vec![("template", val(eval::Value::None))]);
    b.rule_in(&[("target", &["pptx"])], 20, sel(vec![(None, compound(qel("exam", "answer"), &[], None, vec![], vec![]))]), vec![("template", val(eval::Value::None))]);
    b.rule_in(&[("target", &["pptx"])], 21, sel(vec![(None, compound(qel("exam", "mark"), &[], None, vec![], vec![]))]), vec![("template", kw("code"))]);
    b.rule_in(&[("target", &["pptx"])], 22, sel(vec![(None, compound(qel("exam", "markscheme-note"), &[], None, vec![], vec![]))]), vec![("slide-role", kw("notes"))]);
    b.rule(23, sel(vec![(None, compound(qel("exam", "question"), &[], None, vec![], vec![])), (Some(Combinator::Child), compound(part("stack"), &[], None, vec![], vec![])), (Some(Combinator::Child), compound(part("stack"), &[], None, vec![], vec![]))]), vec![("space-before", val(len(0.0, 0.0))), ("space-after", val(len(0.0, 0.0)))]);
    b.rule(23, sel(vec![(None, compound(qel("exam", "part"), &[], None, vec![], vec![])), (Some(Combinator::Child), compound(part("stack"), &[], None, vec![], vec![])), (Some(Combinator::Child), compound(part("stack"), &[], None, vec![], vec![]))]), vec![("space-before", val(len(0.0, 0.0))), ("space-after", val(len(0.0, 0.0)))]);
    b.rule(24, sel(vec![(None, compound(qel("exam", "question"), &[], None, vec![], vec![])), (Some(Combinator::Child), compound(part("stack"), &[], None, vec![], vec![])), (Some(Combinator::Child), compound(part("stack"), &[], None, vec![], vec![])), (Some(Combinator::Child), compound(el("grid"), &[], None, vec![], vec![]))]), vec![("space-before", val(len(0.0, 0.0))), ("space-after", val(len(0.0, 0.0))), ("border-top", val(eval::Value::None)), ("border-bottom", list(vec![val(len(0.4, 0.0)), kw("solid")])), ("row-breakable", val(eval::Value::Bool(true)))]);
    b.rule(24, sel(vec![(None, compound(qel("exam", "part"), &[], None, vec![], vec![])), (Some(Combinator::Child), compound(part("stack"), &[], None, vec![], vec![])), (Some(Combinator::Child), compound(part("stack"), &[], None, vec![], vec![])), (Some(Combinator::Child), compound(el("grid"), &[], None, vec![], vec![]))]), vec![("space-before", val(len(0.0, 0.0))), ("space-after", val(len(0.0, 0.0))), ("border-top", val(eval::Value::None)), ("border-bottom", list(vec![val(len(0.4, 0.0)), kw("solid")])), ("row-breakable", val(eval::Value::Bool(true)))]);
    b.rule(25, sel(vec![(None, compound(qel("exam", "answer"), &[], None, vec![attr("lines", Some((AttrOp::Eq, eval::Value::Int(1))))], vec![]))]), vec![("rule-lines", val(eval::Value::Int(1)))]);
    b.rule(26, sel(vec![(None, compound(qel("exam", "answer"), &[], None, vec![attr("lines", Some((AttrOp::Eq, eval::Value::Int(2))))], vec![]))]), vec![("rule-lines", val(eval::Value::Int(2)))]);
    b.rule(27, sel(vec![(None, compound(qel("exam", "answer"), &[], None, vec![attr("lines", Some((AttrOp::Eq, eval::Value::Int(3))))], vec![]))]), vec![("rule-lines", val(eval::Value::Int(3)))]);
    b.rule(28, sel(vec![(None, compound(qel("exam", "answer"), &[], None, vec![attr("lines", Some((AttrOp::Eq, eval::Value::Int(4))))], vec![]))]), vec![("rule-lines", val(eval::Value::Int(4)))]);
    b.rule(29, sel(vec![(None, compound(qel("exam", "answer"), &[], None, vec![attr("lines", Some((AttrOp::Eq, eval::Value::Int(5))))], vec![]))]), vec![("rule-lines", val(eval::Value::Int(5)))]);
    b.rule(30, sel(vec![(None, compound(qel("exam", "answer"), &[], None, vec![attr("lines", Some((AttrOp::Eq, eval::Value::Int(6))))], vec![]))]), vec![("rule-lines", val(eval::Value::Int(6)))]);
    b.rule(31, sel(vec![(None, compound(qel("exam", "answer"), &[], None, vec![attr("lines", Some((AttrOp::Eq, eval::Value::Int(7))))], vec![]))]), vec![("rule-lines", val(eval::Value::Int(7)))]);
    b.rule(32, sel(vec![(None, compound(qel("exam", "answer"), &[], None, vec![attr("lines", Some((AttrOp::Eq, eval::Value::Int(8))))], vec![]))]), vec![("rule-lines", val(eval::Value::Int(8)))]);
    b.rule(33, sel(vec![(None, compound(qel("exam", "answer"), &[], None, vec![attr("lines", Some((AttrOp::Eq, eval::Value::Int(9))))], vec![]))]), vec![("rule-lines", val(eval::Value::Int(9)))]);
    b.rule(34, sel(vec![(None, compound(qel("exam", "answer"), &[], None, vec![attr("lines", Some((AttrOp::Eq, eval::Value::Int(10))))], vec![]))]), vec![("rule-lines", val(eval::Value::Int(10)))]);
    b.rule(35, sel(vec![(None, compound(qel("exam", "answer"), &[], None, vec![attr("lines", Some((AttrOp::Eq, eval::Value::Int(11))))], vec![]))]), vec![("rule-lines", val(eval::Value::Int(11)))]);
    b.rule(36, sel(vec![(None, compound(qel("exam", "answer"), &[], None, vec![attr("lines", Some((AttrOp::Eq, eval::Value::Int(12))))], vec![]))]), vec![("rule-lines", val(eval::Value::Int(12)))]);
    b.rule(37, sel(vec![(None, compound(qel("exam", "answer"), &[], None, vec![attr("lines", Some((AttrOp::Eq, eval::Value::Int(13))))], vec![]))]), vec![("rule-lines", val(eval::Value::Int(13)))]);
    b.rule(38, sel(vec![(None, compound(qel("exam", "answer"), &[], None, vec![attr("lines", Some((AttrOp::Eq, eval::Value::Int(14))))], vec![]))]), vec![("rule-lines", val(eval::Value::Int(14)))]);
    b.rule(39, sel(vec![(None, compound(qel("exam", "answer"), &[], None, vec![attr("lines", Some((AttrOp::Eq, eval::Value::Int(15))))], vec![]))]), vec![("rule-lines", val(eval::Value::Int(15)))]);
    b.rule(40, sel(vec![(None, compound(qel("exam", "answer"), &[], None, vec![attr("lines", Some((AttrOp::Eq, eval::Value::Int(16))))], vec![]))]), vec![("rule-lines", val(eval::Value::Int(16)))]);
    b.rule(41, sel(vec![(None, compound(qel("exam", "answer"), &[], None, vec![attr("lines", Some((AttrOp::Eq, eval::Value::Int(17))))], vec![]))]), vec![("rule-lines", val(eval::Value::Int(17)))]);
    b.rule(42, sel(vec![(None, compound(qel("exam", "answer"), &[], None, vec![attr("lines", Some((AttrOp::Eq, eval::Value::Int(18))))], vec![]))]), vec![("rule-lines", val(eval::Value::Int(18)))]);
    b.rule(43, sel(vec![(None, compound(qel("exam", "answer"), &[], None, vec![attr("lines", Some((AttrOp::Eq, eval::Value::Int(19))))], vec![]))]), vec![("rule-lines", val(eval::Value::Int(19)))]);
    b.rule(44, sel(vec![(None, compound(qel("exam", "answer"), &[], None, vec![attr("lines", Some((AttrOp::Eq, eval::Value::Int(20))))], vec![]))]), vec![("rule-lines", val(eval::Value::Int(20)))]);
    b.rule(45, sel(vec![(None, compound(qel("exam", "answer"), &[], None, vec![attr("lines", Some((AttrOp::Eq, eval::Value::Int(21))))], vec![]))]), vec![("rule-lines", val(eval::Value::Int(21)))]);
    b.rule(46, sel(vec![(None, compound(qel("exam", "answer"), &[], None, vec![attr("lines", Some((AttrOp::Eq, eval::Value::Int(22))))], vec![]))]), vec![("rule-lines", val(eval::Value::Int(22)))]);
    b.rule(47, sel(vec![(None, compound(qel("exam", "answer"), &[], None, vec![attr("lines", Some((AttrOp::Eq, eval::Value::Int(23))))], vec![]))]), vec![("rule-lines", val(eval::Value::Int(23)))]);
    b.rule(48, sel(vec![(None, compound(qel("exam", "answer"), &[], None, vec![attr("lines", Some((AttrOp::Eq, eval::Value::Int(24))))], vec![]))]), vec![("rule-lines", val(eval::Value::Int(24)))]);
    b.rule(49, sel(vec![(None, compound(qel("exam", "answer"), &[], None, vec![attr("lines", Some((AttrOp::Eq, eval::Value::Int(25))))], vec![]))]), vec![("rule-lines", val(eval::Value::Int(25)))]);
    b.rule(50, sel(vec![(None, compound(qel("exam", "answer"), &[], None, vec![attr("lines", Some((AttrOp::Eq, eval::Value::Int(26))))], vec![]))]), vec![("rule-lines", val(eval::Value::Int(26)))]);
    b.rule(51, sel(vec![(None, compound(qel("exam", "answer"), &[], None, vec![attr("lines", Some((AttrOp::Eq, eval::Value::Int(27))))], vec![]))]), vec![("rule-lines", val(eval::Value::Int(27)))]);
    b.rule(52, sel(vec![(None, compound(qel("exam", "answer"), &[], None, vec![attr("lines", Some((AttrOp::Eq, eval::Value::Int(28))))], vec![]))]), vec![("rule-lines", val(eval::Value::Int(28)))]);
    b.rule(53, sel(vec![(None, compound(qel("exam", "answer"), &[], None, vec![attr("lines", Some((AttrOp::Eq, eval::Value::Int(29))))], vec![]))]), vec![("rule-lines", val(eval::Value::Int(29)))]);
    b.rule(54, sel(vec![(None, compound(qel("exam", "answer"), &[], None, vec![attr("lines", Some((AttrOp::Eq, eval::Value::Int(30))))], vec![]))]), vec![("rule-lines", val(eval::Value::Int(30)))]);
    b.rule(55, sel(vec![(None, compound(qel("exam", "answer"), &[], None, vec![attr("lines", Some((AttrOp::Eq, eval::Value::Int(31))))], vec![]))]), vec![("rule-lines", val(eval::Value::Int(31)))]);
    b.rule(56, sel(vec![(None, compound(qel("exam", "answer"), &[], None, vec![attr("lines", Some((AttrOp::Eq, eval::Value::Int(32))))], vec![]))]), vec![("rule-lines", val(eval::Value::Int(32)))]);
    b.rule(57, sel(vec![(None, compound(qel("exam", "answer"), &[], None, vec![attr("lines", Some((AttrOp::Eq, eval::Value::Int(33))))], vec![]))]), vec![("rule-lines", val(eval::Value::Int(33)))]);
    b.rule(58, sel(vec![(None, compound(qel("exam", "answer"), &[], None, vec![attr("lines", Some((AttrOp::Eq, eval::Value::Int(34))))], vec![]))]), vec![("rule-lines", val(eval::Value::Int(34)))]);
    b.rule(59, sel(vec![(None, compound(qel("exam", "answer"), &[], None, vec![attr("lines", Some((AttrOp::Eq, eval::Value::Int(35))))], vec![]))]), vec![("rule-lines", val(eval::Value::Int(35)))]);
    b.rule(60, sel(vec![(None, compound(qel("exam", "answer"), &[], None, vec![attr("lines", Some((AttrOp::Eq, eval::Value::Int(36))))], vec![]))]), vec![("rule-lines", val(eval::Value::Int(36)))]);
    b.rule(61, sel(vec![(None, compound(qel("exam", "answer"), &[], None, vec![attr("lines", Some((AttrOp::Eq, eval::Value::Int(37))))], vec![]))]), vec![("rule-lines", val(eval::Value::Int(37)))]);
    b.rule(62, sel(vec![(None, compound(qel("exam", "answer"), &[], None, vec![attr("lines", Some((AttrOp::Eq, eval::Value::Int(38))))], vec![]))]), vec![("rule-lines", val(eval::Value::Int(38)))]);
    b.rule(63, sel(vec![(None, compound(qel("exam", "answer"), &[], None, vec![attr("lines", Some((AttrOp::Eq, eval::Value::Int(39))))], vec![]))]), vec![("rule-lines", val(eval::Value::Int(39)))]);
    b.rule(64, sel(vec![(None, compound(qel("exam", "answer"), &[], None, vec![attr("lines", Some((AttrOp::Eq, eval::Value::Int(40))))], vec![]))]), vec![("rule-lines", val(eval::Value::Int(40)))]);
    b.rule_in(&[("variant", &["markscheme"])], 65, sel(vec![(None, compound(qel("exam", "answer"), &[], None, vec![attr("lines", None)], vec![]))]), vec![("rule-lines", val(eval::Value::None))]);
}

// The default stylesheet of the component `plot`.
#[rustfmt::skip]
const TEXT_1: &str = "// The default look of plots (SPEC §13.3): series in a palette of colours\n// that print apart in greyscale too, axes in ink, gridlines (graph paper)\n// left out until a rule shows them.\nplot     { palette: #1f5fa8, #c0392b, #2e8540, #7d3c98; font-size: 9pt; }\nseries   { stroke-width: 1pt; line-join: round; }\nplot axis { stroke: 0.6pt #1a1a1a; }\ngridline { display: none; stroke: 0.3pt #b0b0b0; }\n";

#[rustfmt::skip]
fn sheet_1(b: &mut Builder<'_>) {
    b.rule(1, sel(vec![(None, compound(qel("plot", "plot"), &[], None, vec![], vec![]))]), vec![("palette", list(vec![val(rgba(31, 95, 168, 255)), val(rgba(192, 57, 43, 255)), val(rgba(46, 133, 64, 255)), val(rgba(125, 60, 152, 255))])), ("font-size", val(len(9.0, 0.0)))]);
    b.rule(2, sel(vec![(None, compound(qel("plot", "series"), &[], None, vec![], vec![]))]), vec![("stroke-width", val(len(1.0, 0.0))), ("line-join", kw("round"))]);
    b.rule(3, sel(vec![(None, compound(qel("plot", "plot"), &[], None, vec![], vec![])), (Some(Combinator::Descendant), compound(el("axis"), &[], None, vec![], vec![]))]), vec![("stroke", list(vec![val(len(0.6, 0.0)), val(rgba(26, 26, 26, 255))]))]);
    b.rule(4, sel(vec![(None, compound(qel("plot", "gridline"), &[], None, vec![], vec![]))]), vec![("display", val(eval::Value::None)), ("stroke", list(vec![val(len(0.3, 0.0)), val(rgba(176, 176, 176, 255))]))]);
}

// The default stylesheet of the component `timer`.
#[rustfmt::skip]
const TEXT_2: &str = "// The countdown's default look (SPEC §13.4): figures of one width, so\n// that the reserved box measured at its longest time covers every value.\ncountdown { font: \"Source Code Pro\", \"New Computer Modern\"; }\n";

#[rustfmt::skip]
fn sheet_2(b: &mut Builder<'_>) {
    b.rule(1, sel(vec![(None, compound(qel("timer", "countdown"), &[], None, vec![], vec![]))]), vec![("font", list(vec![val(str("Source Code Pro")), val(str("New Computer Modern"))]))]);
}

// The default stylesheet of the component `inputs`.
#[rustfmt::skip]
const TEXT_3: &str = "// The default look of the controls (SPEC §13.5): on a static target each\n// shows its caption, *Launch angle: 45°*, which needs no styling of its\n// own. `#inputs[..]` groups controls; it is a block like any other.\n";

#[rustfmt::skip]
fn sheet_3(_b: &mut Builder<'_>) {
}
