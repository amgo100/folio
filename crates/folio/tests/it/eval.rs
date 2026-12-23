//! Evaluation (SPEC §2.1, §4.4): the language, the content tree, memoised
//! calls, the variant as a tracked key, the sandbox and resource limits.

use std::collections::BTreeMap;
use std::sync::{Arc, Mutex};

use ecow::EcoVec;
use folio::diag;
use folio::eval::{Content, Value};
use folio::{Date, Event, Limits, Name, Registry, Target, World};
use folio_component::{
    Body, Component, ComponentManifest, ComponentName, Declarations, ElementKind, ElementSchema,
    FieldDecl, FieldType,
};

const MANIFEST: &str = "\
[project]
entry = \"main.fol\"
edition = \"2027\"
compiler = \"0.0.0\"
";

const VARIANTS: &str = "\
[project]
entry = \"main.fol\"
edition = \"2027\"
compiler = \"0.0.0\"

[variants.exam]
targets = [\"pdf\"]

[variants.markscheme]
targets = [\"pdf\"]
";

/// A world with the logged names of the queries it executed.
struct Logged {
    world: World,
    log: Arc<Mutex<Vec<String>>>,
}

impl Logged {
    fn new(manifest: &str, files: &[(&str, &str)]) -> Self {
        Self::with(World::builder(), manifest, files)
    }

    fn with(builder: folio::WorldBuilder, manifest: &str, files: &[(&str, &str)]) -> Self {
        let log = Arc::new(Mutex::new(Vec::new()));
        let sink = log.clone();
        let mut world = builder
            .on_event(move |event| {
                if let Event::Execute { query } = event {
                    sink.lock().unwrap().push(query.to_string());
                }
            })
            .build(manifest, None)
            .unwrap();
        for (path, text) in files {
            if path.ends_with(".fol") || path.ends_with(".fsty") {
                world.set_source(path, text).unwrap();
            } else {
                world.set_file(path, text.as_bytes()).unwrap();
            }
        }
        Self { world, log }
    }

    /// How often each query ran since the log was last taken.
    fn take(&self) -> BTreeMap<String, usize> {
        let mut counts = BTreeMap::new();
        for query in std::mem::take(&mut *self.log.lock().unwrap()) {
            *counts.entry(query).or_insert(0) += 1;
        }
        counts
    }

    fn calls(&self) -> usize {
        self.take().get("call_closure").copied().unwrap_or(0)
    }

    /// The plain text of a variant's content; panics with the diagnostics
    /// if there are errors.
    fn text(&self, variant: Option<&str>) -> String {
        plain(&self.content(variant))
    }

    fn content(&self, variant: Option<&str>) -> Content {
        let variant = variant.map(|v| Name::new(v).unwrap());
        let compiled = folio::compile(&self.world, Target::Pdf, variant.as_ref()).unwrap();
        // Warnings that a feature is not laid out or implemented yet do
        // not concern evaluation.
        let diagnostics: Vec<_> = compiled
            .diagnostics
            .iter()
            .filter(|d| {
                d.severity != folio::Severity::Warning
                    || !(d
                        .message
                        .ends_with("is not laid out yet, so the output leaves it out")
                        || d.message
                            .ends_with("are not laid out yet, so the output leaves them out")
                        || d.message
                            .ends_with("is not laid out yet, so the output shows at most its box")
                        || d.message
                            .ends_with("is not implemented yet, so this declaration has no effect"))
            })
            .cloned()
            .collect();
        assert!(
            diagnostics.is_empty(),
            "{}",
            diag::render(&self.world, &diagnostics, false)
        );
        folio::evaluate(&self.world, variant.as_ref())
            .unwrap()
            .expect("the document evaluates")
    }

    /// The rendered diagnostics of the build without variants.
    fn errors(&self) -> String {
        let compiled = folio::compile(&self.world, Target::Pdf, None).unwrap();
        assert!(compiled.has_errors(), "expected errors");
        diag::render(&self.world, &compiled.diagnostics, false)
    }
}

/// The text of content with runs of spaces collapsed and the ends trimmed.
fn plain(content: &Content) -> String {
    content
        .plain_text()
        .split_whitespace()
        .collect::<Vec<_>>()
        .join(" ")
}

fn text(main: &str) -> String {
    Logged::new(MANIFEST, &[("main.fol", main)]).text(None)
}

fn repr(main: &str) -> String {
    Logged::new(MANIFEST, &[("main.fol", main)])
        .content(None)
        .repr()
        .to_string()
}

fn errors(main: &str) -> String {
    Logged::new(MANIFEST, &[("main.fol", main)]).errors()
}

/// The first line of each diagnostic: `error: ...`.
fn messages(main: &str) -> Vec<String> {
    errors(main)
        .lines()
        .filter(|l| l.starts_with("error") || l.starts_with("warning"))
        .map(str::to_owned)
        .collect()
}

// ---- The language ----

#[test]
fn expressions() {
    assert_eq!(text("#(1 + 2 * 3) #(7 / 2) #(-(2 - 5))"), "7 3.5 3");
    assert_eq!(
        text("#(\"ab\" + \"c\") #(\"ab\" * 2) #(1 == 1.0) #(2 < 1)"),
        "abc abab true false"
    );
    assert_eq!(
        text("#(true and not false) #(false or true) #(2 in (1, 2))"),
        "true true true"
    );
    assert_eq!(
        text("#(2pt + 1pt) #(1cm / 1cm) #(50% * 2) #(90deg / 2) #(1fr + 1fr)"),
        "3.0pt 1 100.0% 45.0deg 2.0fr"
    );
    assert_eq!(
        text("#(1em + 2pt) #(2.4s + 600ms) #(5min / 2)"),
        "2.0pt + 1.0em 3.0s 150.0s"
    );
    assert_eq!(
        text("#calc.pow(2, 10) #calc.sqrt(16) #calc.max(1, 5, 3) #calc.rem(7, 3)"),
        "1024 4 5 1"
    );
    assert_eq!(
        text("#type(1) #type(\"a\") #type(none) #repr((1,)) #repr((a: 1))"),
        "int str none (1,) (a: 1)"
    );
    assert_eq!(text("#str(12) #int(\"7\") #float(3) #int(2.9)"), "12 7 3 2");
    assert_eq!(
        text("#rgb(\"1f5fa8\") #rgb(255, 0, 0)"),
        "rgb(\"1f5fa8\") rgb(\"ff0000\")"
    );
}

#[test]
fn bindings_functions_and_control_flow() {
    let main = "\
#let add(a, b: 1) = a + b
#let total(..xs) = xs.pos().sum()
#let sum = { let c = 0; for i in range(5) { c += i }; c }
#add(1) #add(1, b: 2) #total(1, 2, 3) #sum

#let first-even(xs) = { for x in xs { if calc.even(x) { return x } }; none }
#first-even((1, 3, 4, 6))
#{ let n = 0; while true { n += 1; if n == 3 { break } }; n }
#for x in range(5) { if x == 2 { continue }; str(x) }
#let fact(n) = if n <= 1 { 1 } else { n * fact(n - 1) }
#fact(10)
#let twice(f, x) = f(f(x))
#twice(x => x * 3, 2)
#let add5 = add.with(5)
#add5(b: 10)
";
    assert_eq!(text(main), "2 3 6 10 4 3 0134 3 628 800 18 15");
}

#[test]
fn collections_and_destructuring() {
    let main = "\
#let d = (a: 1, b: 2)
#d.insert(\"c\", 3)
#d.keys().join(\",\") #d.at(\"b\") #d.c #d.at(\"z\", default: 0)
#(1, 2, 3).map(x => x * 2).fold(0, (a, b) => a + b)
#((3, 1, 2).sorted().map(str).join()) #(1, 2, 3).filter(calc.odd).len()
#let (a, .., z) = (1, 2, 3, 4)
#(a + z)
#let (x, y: w) = (x: 1, y: 2)
#(x + w)
#let arr = (1, 2)
#{ arr.at(0) = 5; arr.push(7) }
#arr.at(0) #arr.len() #arr.last()
#{ let (p, q) = (1, 2); (p, q) = (q, p); str(p) + str(q) }
#(\"a,b\".split(\",\").rev().join()) #\"Hello\".slice(1, 3) #\"Hello\".upper()
#for (k, v) in (x: 1, y: 2) [#k=#v ]
#(1, (2, (3,))).flatten().len() #(\"a\", \"b\").enumerate().at(1).at(0)
";
    assert_eq!(
        text(main),
        "a,b,c 2 3 0 12 123 2 5 3 5 3 7 21 ba el HELLO x=1 y=2 3 1"
    );
}

#[test]
fn edge_cases_of_operators_and_places() {
    // Repeating an empty value does not loop, however large the count.
    assert_eq!(
        text(
            "#(\"\" * 1000000000000000000).len() #(() * 9223372036854775807).len()#([] * 1000000000)"
        ),
        "0 0"
    );
    // Functions named like mutating methods, in modules and dictionaries.
    let logged = Logged::new(
        MANIFEST,
        &[
            (
                "main.fol",
                "#import \"lib.fol\" as lib\n#lib.insert(1) #let d = (push: x => x * 2)\n#d.push(3)\n",
            ),
            ("lib.fol", "#let insert(x) = x + 1\n"),
        ],
    );
    assert_eq!(logged.text(None), "2 6");
    // A plain assignment adds a dictionary key; a compound one needs it.
    assert_eq!(text("#let d = (:)\n#{ d.x = 1; d.x += 1 }#d.x"), "2");
    assert_eq!(
        messages("#let d = (:)\n#{ d.x += 1 }"),
        ["error: dictionary does not contain key \"x\""]
    );
    // Division rounds down, the remainder keeps the dividend's sign.
    assert_eq!(
        text("#calc.quo(-7, 2) #calc.quo(7, -2) #calc.quo(7, 2) #calc.rem(-7, 2)"),
        "−4 −4 3 −1"
    );
    // A result that is not a number is an error, not zero.
    assert_eq!(
        messages("#calc.pow(-8, 0.5)"),
        ["error: the result is not a number"]
    );
    // And so is one too large to be finite, as for integers (D-595-1).
    for overflow in ["#calc.exp(1000)", "#(1e308 * 10)", "#calc.pow(10.0, 400)"] {
        assert_eq!(
            messages(overflow),
            ["error: the result is too large"],
            "{overflow}"
        );
    }
    assert_eq!(
        messages("#calc.pow(10, 400)"),
        ["error: the result is too large"]
    );
    // A literal keeps its spelling, which `num` and formulas write.
    assert_eq!(messages("#(1e400 * 1)"), ["error: the result is too large"]);
    // A string that spells such a number is worded as the data readers
    // word it.
    for (string, written) in [("1e400", "1e400"), ("inf", "inf"), (" nan", "nan")] {
        assert_eq!(
            messages(&format!("#float(\"{string}\")")),
            [format!("error: `{written}` is not a number Folio can hold")]
        );
    }
}

#[test]
fn markup_becomes_a_content_tree() {
    assert_eq!(
        repr("= Forces <sec:forces>\n\nA *ball* is _thrown_. See @sec:forces.\n"),
        "[heading(level: 1, body: [\"Forces\"]) <sec:forces>, parbreak, \"A\", space, \
         strong(body: [\"ball\"]), space, \"is\", space, emph(body: [\"thrown\"]), \". See\", \
         space, ref(target: <sec:forces>), \".\", space]"
    );
    assert_eq!(
        repr("- one\n+ two\n/ Term: desc\n"),
        "[list-item(body: [\"one\"]), space, enum-item(body: [\"two\"]), space, \
         terms-item(term: [\"Term\"], body: [\"desc\"]), space]"
    );
    assert_eq!(
        repr("`code` $x^2$\n```rust\nfn main() {}\n```"),
        "[raw(text: \"code\", block: false), space, \
         math(block: false, tree: formula([attach([x], sup: [num(2)])])), \
         space, raw(text: \"fn main() {}\", block: true, lang: \"rust\")]"
    );
    // Values in markup show as text; content blocks and functions join.
    assert_eq!(
        repr("#let greet(name) = [Hello *#name*]\n#greet(\"Ada\")"),
        "[\"Hello\", space, strong(body: [\"Ada\"])]"
    );
    assert_eq!(repr("#none#(1, 2)"), "[\"(1, 2)\"]");
}

#[test]
fn labels_attach_to_the_element_before_them() {
    assert_eq!(
        repr("*A* <first>\n"),
        "[strong(body: [\"A\"]) <first>, space]"
    );
    assert_eq!(
        messages("Some text <lbl>\n"),
        ["error: a label must follow an element"]
    );
    assert_eq!(
        messages("*a* <x> <y>\n"),
        ["error: this element already has a label"]
    );
}

/// The labels of the elements in a content tree, by element name, in
/// document order.
fn labels(main: &str) -> Vec<(String, String)> {
    fn walk(content: &Content, out: &mut Vec<(String, String)>) {
        for node in content.nodes() {
            if let folio_core::eval::Node::Element(element) = node {
                if let Some(label) = &element.label {
                    out.push((element.name.to_string(), label.to_string()));
                }
                for (_, value) in element.fields.iter() {
                    if let Value::Content(body) = value {
                        walk(body, out);
                    }
                }
            }
        }
    }
    let mut out = Vec::new();
    walk(
        &Logged::new(MANIFEST, &[("main.fol", main)]).content(None),
        &mut out,
    );
    out
}

#[test]
fn a_label_ending_an_items_first_line_labels_the_item() {
    let pairs = |list: &[(&str, &str)]| -> Vec<(String, String)> {
        list.iter()
            .map(|(a, b)| (a.to_string(), b.to_string()))
            .collect()
    };
    // With sub-items.
    let text =
        "+ A ball is thrown upwards. <q1>\n  + Find its height. <q1a>\n  + Find the time. <q1b>\n";
    assert_eq!(
        labels(text),
        pairs(&[
            ("enum-item", "q1"),
            ("enum-item", "q1a"),
            ("enum-item", "q1b")
        ])
    );
    // With a second paragraph.
    let text = "+ Fourth <q4>\n\n  More about it.\n";
    assert_eq!(labels(text), pairs(&[("enum-item", "q4")]));
    // After an inline element, as a heading's label.
    assert_eq!(labels("+ See *this* <a>\n"), pairs(&[("enum-item", "a")]));
    assert_eq!(labels("- See *this* <a>\n"), pairs(&[("list-item", "a")]));
    assert_eq!(
        labels("/ Term: See *this* <a>\n"),
        pairs(&[("terms-item", "a")])
    );
    // An item that ends with its marks (#366), and one with a nested list.
    assert_eq!(
        labels("+ Calculate the current. *[2]* <wire:i>\n"),
        pairs(&[("enum-item", "wire:i")])
    );
    assert_eq!(
        labels(
            "+ A wire carries a current. <wire>\n  - Its length is 2 m.\n  - Its area is 1 mm².\n"
        ),
        pairs(&[("enum-item", "wire")])
    );
    // A label within the line still labels the element before it.
    assert_eq!(labels("+ See *this* <a> here\n"), pairs(&[("strong", "a")]));
    // A description that starts on the line after its term.
    assert_eq!(
        labels("/ Velocity:\n  The rate of change of position. <def:v>\n"),
        pairs(&[("terms-item", "def:v")])
    );
    // A display keeps a label after it, on the first line or below.
    assert_eq!(labels("+ $ E = m c^2 $ <eq>\n"), pairs(&[("math", "eq")]));
    assert_eq!(
        labels("+ The energy is\n  $ E = m c^2 $\n  <eq>\n"),
        pairs(&[("math", "eq")])
    );
    // With sub-items after it, the display keeps it alone.
    assert_eq!(
        labels("+ $ E = m c^2 $ <eq>\n  + Sub <s>\n"),
        pairs(&[("math", "eq"), ("enum-item", "s")])
    );
    // A figure, which floats, keeps it too.
    assert_eq!(labels("+ #figure[Body] <f>\n"), pairs(&[("figure", "f")]));
    assert_eq!(
        labels("+ Text\n  #figure[Body]\n  <f>\n"),
        pairs(&[("figure", "f")])
    );
    // A footnote or sidenote does not take it.
    assert_eq!(
        labels("+ Air resistance is negligible.#footnote[Take g.] <c>\n"),
        pairs(&[("enum-item", "c")])
    );
    // Comments do not end or take the first line.
    assert_eq!(
        labels("+ // TODO marks\n  A ball is thrown upwards. <q1>\n"),
        pairs(&[("enum-item", "q1")])
    );
    assert_eq!(
        labels("+ Find its height. <q1a> /* 2 marks */\n"),
        pairs(&[("enum-item", "q1a")])
    );
    // An inline element over two lines does not end the first line.
    assert_eq!(
        labels("+ *bold\n  text* <a>\n"),
        pairs(&[("enum-item", "a")])
    );
    // Below another element, on a line of its own, it labels that element.
    assert_eq!(
        labels("+ Text\n  #footnote[x]\n  <c>\n"),
        pairs(&[("footnote", "c")])
    );
}

#[test]
fn a_label_ending_a_headings_line_labels_the_heading() {
    let pairs = |list: &[(&str, &str)]| -> Vec<(String, String)> {
        list.iter()
            .map(|(a, b)| (a.to_string(), b.to_string()))
            .collect()
    };
    // After an inline element, as after an item's (SPEC §4.2, D-348-2).
    assert_eq!(labels("= See *this* <a>\n"), pairs(&[("heading", "a")]));
    assert_eq!(
        labels("== Forces and _motion_ <sec:forces>\n"),
        pairs(&[("heading", "sec:forces")])
    );
    assert_eq!(labels("= Plain <a>\n"), pairs(&[("heading", "a")]));
    // Followed by a paragraph, and at the end of a file.
    assert_eq!(
        labels("= See *this* <a>\n\nText.\n"),
        pairs(&[("heading", "a")])
    );
    assert_eq!(labels("= See $x$ <a>"), pairs(&[("heading", "a")]));
    // A second label is an error, as after any element.
    assert_eq!(
        messages("= See *this* <a> <b>\n"),
        ["error: this element already has a label"]
    );
    // The heading's body keeps its inline elements.
    assert_eq!(
        repr("= See *this* <a>\n"),
        "[heading(level: 1, body: [\"See\", space, strong(body: [\"this\"])]) <a>, space]"
    );
}

/// SPEC §4.2, D-521-1: a heading's line ends at its label, so text after
/// the label on that line is an error.
#[test]
fn text_after_a_headings_label_is_an_error() {
    let error = "error: a heading ends at its label";
    assert_eq!(messages("= Forces <f> and motion\n"), [error]);
    assert_eq!(messages("= Forces <f> *and* motion\n"), [error]);
    assert_eq!(messages("== Forces <f> $x$\n\nText.\n"), [error]);
    // A label at the end of the line, before a comment or spaces, or
    // followed by text on the next line, is no error.
    for ok in [
        "= Forces <f>\n",
        "= Forces <f>   \n",
        "= Forces <f> // note\n",
        "= Forces <f>",
        "= Forces <f>\nText.\n",
        "= Forces <f>\n\nText.\n",
        "= Forces <f> /* a\n */ Text.\n",
        "= Forces <f>\rText.\r",
        "= Forces <f> #let g = 9.81\n",
    ] {
        // `repr` fails on any diagnostic.
        repr(ok);
    }
    // A node that does not parse is reported once, by the parser.
    assert!(!messages("= Forces <f> #\n").iter().any(|m| m == error));
    // A label after another element in running text is unaffected.
    repr("*A* <a> text\n");
}

#[test]
fn a_label_below_an_items_first_line_is_an_error() {
    // On a line of its own after the sub-items: it labelled the last
    // sub-item before.
    let text = "+ First\n  + Sub a\n  <q1>\n";
    assert_eq!(
        messages(text),
        ["error: a label on a line of its own in an item labels nothing"]
    );
    // At the end of a later line of text.
    assert_eq!(
        messages("+ First\n  more text <q1>\n"),
        ["error: only a label that ends an item's first line labels it"]
    );
    // A statement's line is the first line.
    assert_eq!(
        messages("+ #let g = 9.81\n  A ball falls. <q1>\n"),
        ["error: only a label that ends an item's first line labels it"]
    );
    // A second label, with the item labelled already.
    assert!(
        errors("+ Q <a>\n  more text <b>\n")
            .contains("the item has its label already, on its first line")
    );
    // Below a sub-item, on a line of its own; after other text too.
    assert_eq!(
        messages("+ Text\n  more text\n  <c>\n"),
        ["error: a label on a line of its own in an item labels nothing"]
    );
    // A label that starts a line with more after it is not on a line of
    // its own.
    assert_eq!(
        messages("+ First\n  <d> more text\n"),
        ["error: only a label that ends an item's first line labels it"]
    );
    // After a construct that failed, nothing takes it: a reference to it
    // finds no element.
    let failed = errors("+ #figure(bad: 1)[x] <f>\n  more text <g>\n\nSee @f.\n");
    assert!(
        failed.contains("no element has the label `<f>`"),
        "{failed}"
    );
    assert!(failed.contains("fix that construct first"), "{failed}");
    // A label ending a later line of text, with more after it.
    assert!(
        errors("+ A ball is thrown\n  upwards. <q1>\n  + Find its height. <q1a>\n")
            .contains("to label the item, write the label at the end of its first line")
    );
    // A second label after a labelled display.
    assert_eq!(
        messages("+ $ E = m c^2 $ <eq> <eq2>\n"),
        ["error: this element already has a label"]
    );
    // A label in the middle of the first line, after text.
    assert_eq!(
        messages("+ Some <a> text\n"),
        ["error: a label must follow an element"]
    );
    // The hint when a display took the first line's label.
    assert!(
        errors("+ $ x $ <a>\n  more text <b>\n")
            .contains("went to the display or figure before it")
    );
    // A label at the end of an element on a later line still labels it.
    assert_eq!(
        labels("+ First\n  more *text* <t>\n"),
        vec![("strong".to_string(), "t".to_string())]
    );
}

#[test]
fn modules_import_and_include() {
    let logged = Logged::new(
        MANIFEST,
        &[
            (
                "main.fol",
                "#import \"lib/util.fol\": inc, base as b\n\
                 #import \"lib/util.fol\"\n\
                 #import \"lib/util.fol\" as u\n\
                 #inc(1) #b #util.base #u.inc(b)\n\
                 #{ import \"lib/util.fol\": *; double(base) }\n\
                 #include \"chapters/one.fol\"\n",
            ),
            (
                "lib/util.fol",
                "#let base = 10\n#let inc(x) = x + 1\n#let double(x) = 2 * x\n",
            ),
            (
                "chapters/one.fol",
                "#import \"/lib/util.fol\": base\nChapter #base.\n",
            ),
        ],
    );
    assert_eq!(logged.text(None), "2 10 10 11 20 Chapter 10.");
}

// ---- Errors ----

#[test]
fn errors_point_at_their_source_and_calls() {
    assert_eq!(messages("#x"), ["error: unknown variable: x"]);
    assert_eq!(
        messages("#(1 + \"a\")"),
        ["error: cannot add an int and a str"]
    );
    assert_eq!(
        messages("#let f(x) = x\n#f()"),
        ["error: missing argument: x"]
    );
    assert_eq!(
        messages("#let f(x) = x\n#f(1, y: 2)"),
        ["error: unexpected argument: y"]
    );
    assert_eq!(
        messages("#let x = 1\n#let f() = { x = 2 }\n#f()"),
        ["error: variables from outside the function are read-only and cannot be changed"]
    );
    assert_eq!(
        messages("#break"),
        ["error: cannot break outside of a loop"]
    );
    assert_eq!(
        messages("#assert(1 > 2, message: \"no\")"),
        ["error: assertion failed: no"]
    );

    // An error in a function points at its body, and at the call.
    let logged = Logged::new(
        MANIFEST,
        &[
            ("main.fol", "#import \"lib.fol\": f\n#f(0)\n"),
            ("lib.fol", "#let f(x) = 1 / x\n"),
        ],
    );
    assert_eq!(
        logged.errors(),
        "\
error: cannot divide by zero
  ┌─ lib.fol:1:13
  │
1 │ #let f(x) = 1 / x
  │             ^^^^^
  │
  ┌─ main.fol:2:2
  │
2 │ #f(0)
  │  ---- in this call of `f`

"
    );
}

#[test]
fn syntax_errors_add_no_errors_of_their_own() {
    // Only the syntax error is reported, not errors that follow from it.
    let messages = messages("#let f(x = \n#f(1)\n");
    assert!(
        messages.iter().all(|m| !m.contains("unknown variable")),
        "{messages:?}"
    );
}

/// The content of the build without variants, which has errors, and the
/// first lines of its diagnostics.
fn partial(files: &[(&str, &str)]) -> (String, Vec<String>) {
    let logged = Logged::new(MANIFEST, files);
    let messages = logged
        .errors()
        .lines()
        .filter(|l| l.starts_with("error") || l.starts_with("warning"))
        .map(str::to_owned)
        .collect();
    let content = folio::evaluate(&logged.world, None)
        .unwrap()
        .expect("the document evaluates around its errors");
    (content.repr().to_string(), messages)
}

#[test]
fn failing_constructs_become_error_markers() {
    // An error in a paragraph: a marker in its place, and the rest of the
    // file still evaluates (SPEC §12.2).
    let (repr, messages) = partial(&[("main.fol", "A #(1 + \"a\") b.\n\nNext.\n")]);
    assert_eq!(
        repr,
        "[\"A\", space, error(message: \"cannot add an int and a str\", body: \
         [\"[error]\"]), space, \"b.\", parbreak, \"Next.\", space]"
    );
    assert_eq!(messages, ["error: cannot add an int and a str"]);

    // A syntax error in code, which runs on to the stray bracket, and the
    // bracket: a marker each, and only the syntax errors are reported.
    let (repr, messages) = partial(&[("main.fol", "A #f(1, b.\n\nNext ] here.\n")]);
    assert_eq!(
        repr,
        "[\"A\", space, error(message: \"this does not parse\", body: [\"[error]\"]), \
         space, error(message: \"this does not parse\", body: [\"[error]\"]), space, \
         \"here.\", space]"
    );
    assert!(messages.iter().all(|m| !m.contains("unknown variable")));

    // A heading keeps its marker inside it.
    let (repr, _) = partial(&[("main.fol", "= Forces #x\n")]);
    assert!(
        repr.starts_with("[heading(level: 1, body: [\"Forces\", space, error("),
        "{repr}"
    );
}

#[test]
fn a_failed_compound_assignment_keeps_the_variable() {
    // The operation fails and is reported; the variable keeps its value,
    // so its later uses see it rather than `none`.
    let (repr, messages) = partial(&[(
        "main.fol",
        "#let x = 1\n#let s = \"ab\"\n#let a = (1,)\n\
         #{ x += \"a\" } #{ s *= -1 } #{ a -= 1 } #{ x /= 0 }\n\
         #x #s #a.len()\n",
    )]);
    assert_eq!(
        messages,
        [
            "error: cannot add an int and a str",
            "error: cannot repeat a negative number of times",
            "error: cannot subtract an array and an int",
            "error: cannot divide by zero",
        ]
    );
    assert!(
        repr.ends_with(
            "script-number(value: \"1\", body: [\"1\"]), space, \"ab\", space, \
             script-number(value: \"1\", body: [\"1\"]), space]"
        ),
        "{repr}"
    );
    // A sum that grows the place in place still works.
    assert_eq!(
        text("#let s = \"a\"\n#{ s += \"b\" }\n#let c = [x]\n#{ c += \"y\" }\n#s #c"),
        "ab xy"
    );
}

#[test]
fn a_stray_break_or_return_in_a_file_fails_only_itself() {
    // Each is an error at its own span, the construct it came from becomes
    // a marker, and the rest of the file evaluates (SPEC §12.2).
    let main = "A #break B\n\n#if true { return } C\n\n#continue\n\n\
                #{ (return) + 1 } D\n";
    let (repr, messages) = partial(&[("main.fol", main)]);
    assert_eq!(
        messages,
        [
            "error: cannot break outside of a loop",
            "error: cannot return outside of a function",
            "error: cannot continue outside of a loop",
            "error: cannot add a none and an int",
        ]
    );
    assert_eq!(repr.matches("error(").count(), 4, "{repr}");
    for text in ["\"A\"", "\"B\"", "\"C\"", "\"D\""] {
        assert!(repr.contains(text), "{text} in {repr}");
    }
    // The return points at itself, not at the file.
    let errors = errors("#if true { return }\n");
    assert!(errors.contains("^^^^^^"), "{errors}");
    // In a loop or a function they still leave it.
    assert_eq!(
        text("#for i in range(5) [#i #if i == 2 { break }]\n#let f() = { return 7; 8 }\n#f()"),
        "0 1 2 7"
    );
}

#[test]
fn data_files_keep_the_order_of_their_keys() {
    let logged = Logged::new(
        MANIFEST,
        &[
            (
                "main.fol",
                "#json(\"d.json\").keys().join(\",\") \
                 #json(\"d.json\").m.keys().join(\",\") \
                 #toml(\"d.toml\").keys().join(\",\") \
                 #toml(\"d.toml\").b.keys().join(\",\")\n",
            ),
            (
                "d.json",
                "{\"z\": 1, \"a\": 2, \"m\": {\"y\": 1, \"b\": 2}}",
            ),
            ("d.toml", "z = 1\na = 2\n[b]\ny = 1\nc = 2\n[a2]\nq = 1\n"),
            ("d.yaml", "z: 1\na: 2\nm:\n  y: 1\n  b: 2\n"),
        ],
    );
    assert_eq!(logged.text(None), "z,a,m y,b z,a,b,a2 y,c");
    let mut logged = logged;
    logged
        .world
        .set_source(
            "main.fol",
            "#yaml(\"d.yaml\").keys().join(\",\") #yaml(\"d.yaml\").m.keys().join(\",\")\n",
        )
        .unwrap();
    assert_eq!(logged.text(None), "z,a,m y,b");
}

#[test]
fn a_failed_binding_fails_its_uses_quietly() {
    // The `let` fails and is reported; its uses become markers without
    // errors of their own, and the other bindings still work.
    let (repr, messages) = partial(&[(
        "main.fol",
        "#let x = 1 + \"a\"\n#let y = 2\n#x #y #(x + 1) #{ x = 3 }\n",
    )]);
    assert_eq!(messages, ["error: cannot add an int and a str"]);
    assert_eq!(repr.matches("error(").count(), 4, "{repr}");
    assert!(repr.contains("\"2\""), "{repr}");

    // A function that uses it fails where it is made and where it is
    // called, quietly; a failed binding shadows a global of its name.
    let (repr, messages) = partial(&[(
        "main.fol",
        "#let x = 1 / 0\n#let f() = x\n#f() #let calc = 1 / 0\n#calc.max(1, 2)\n",
    )]);
    assert_eq!(
        messages,
        [
            "error: cannot divide by zero",
            "error: cannot divide by zero"
        ]
    );
    assert_eq!(repr.matches("error(").count(), 5, "{repr}");
    assert!(!repr.contains("\"2\""), "{repr}");

    // A label after a construct that failed is dropped, not given to the
    // marker.
    let (repr, messages) = partial(&[("main.fol", "#f(1) <a>\n")]);
    assert_eq!(messages, ["error: unknown variable: f"]);
    assert!(!repr.contains("<a>"), "{repr}");

    // Across files: the importer neither reports the missing binding nor
    // loses the ones that work.
    let (repr, messages) = partial(&[
        (
            "main.fol",
            "#import \"lib.fol\": a, b\n#import \"lib.fol\"\n#a #b #lib.a\n",
        ),
        ("lib.fol", "#let a = 1 / 0\n#let b = 2\n"),
    ]);
    assert_eq!(messages, ["error: cannot divide by zero"]);
    assert!(repr.contains("\"2\""), "{repr}");
    assert_eq!(repr.matches("error(").count(), 2, "{repr}");
}

#[test]
fn errors_in_functions_fail_the_markup_that_calls_them() {
    // Markup inside code does not recover: the error reaches the call in
    // the file's markup, with its trace, and the call becomes the marker.
    let logged = Logged::new(
        MANIFEST,
        &[
            ("main.fol", "#import \"lib.fol\": f\nBefore #f(0) after.\n"),
            ("lib.fol", "#let f(x) = [Result: #(1 / x)]\n"),
        ],
    );
    let compiled = folio::compile(&logged.world, Target::Pdf, None).unwrap();
    assert_eq!(compiled.diagnostics.len(), 1);
    let error = &compiled.diagnostics[0];
    assert_eq!(error.message, "cannot divide by zero");
    assert_eq!(error.related.len(), 1);
    assert!(compiled.output.is_some());
    let content = folio::evaluate(&logged.world, None).unwrap().unwrap();
    assert_eq!(
        plain(&content),
        "Before [error] after.",
        "{}",
        content.repr()
    );

    // A label that cannot attach is reported, and the markup goes on.
    let (repr, messages) = partial(&[("main.fol", "Text <a> more *b* <b> <c>\n")]);
    assert_eq!(
        messages,
        [
            "error: a label must follow an element",
            "error: this element already has a label"
        ]
    );
    assert!(repr.contains("strong(body: [\"b\"]) <b>"), "{repr}");
}

#[test]
fn going_too_deep_is_recovered_from() {
    let (repr, messages) = partial(&[("main.fol", "#let f(n) = f(n + 1)\n#f(0) More.\n")]);
    assert_eq!(messages.len(), 1, "{messages:?}");
    assert!(messages[0].contains("nested more than"), "{messages:?}");
    assert!(repr.contains("\"More.\""), "{repr}");
}

#[test]
fn exceeding_a_limit_is_not_recovered_from() {
    // Everything after the loop would exceed the limit too.
    let logged = limited(
        SMALL,
        &[("main.fol", "#while true {}\nMore text #(1 + 1).\n")],
    );
    let compiled = folio::compile(&logged.world, Target::Pdf, None).unwrap();
    assert_eq!(compiled.diagnostics.len(), 1, "{:?}", compiled.diagnostics);
    let content = folio::evaluate(&logged.world, None).unwrap();
    assert!(content.is_none(), "{:?}", content.map(|c| c.repr()));
    assert!(compiled.output.is_none());
}

#[test]
fn missing_imports_are_reported_once() {
    assert_eq!(
        messages("#import \"nope.fol\": x\n"),
        ["error: file `nope.fol` not found"]
    );
    assert_eq!(
        messages("#import \"../outside.fol\": x\n"),
        ["error: `../outside.fol` is not a path in the project"]
    );
    assert_eq!(
        messages("#let p = \"lib.fol\"\n#import p: x\n"),
        ["error: the path must be written as a string"]
    );
}

#[test]
fn cyclic_imports_are_errors() {
    let logged = Logged::new(
        MANIFEST,
        &[
            ("main.fol", "#import \"a.fol\": x\n#x\n"),
            ("a.fol", "#import \"b.fol\": y\n#let x = y\n"),
            ("b.fol", "#import \"a.fol\": x\n#let y = 1\n"),
        ],
    );
    let errors = logged.errors();
    assert!(errors.starts_with("error: cyclic import\n"), "{errors}");
    // The import that closes the cycle is the error.
    assert!(errors.contains("a.fol:1:9"), "{errors}");

    let logged = Logged::new(MANIFEST, &[("main.fol", "#include \"main.fol\"\n")]);
    assert!(logged.errors().starts_with("error: cyclic import\n"));
}

// ---- Memoisation ----

#[test]
fn editing_a_function_reevaluates_only_its_callers() {
    let mut logged = Logged::new(
        MANIFEST,
        &[
            (
                "main.fol",
                "#import \"lib.fol\": f, g\n\
                 #let h(x) = { g(x) + 1 }\n\
                 = Results\n\n\
                 #f(1) #g(2) #h(3)\n",
            ),
            ("lib.fol", "#let f(x) = { x + 1 }\n#let g(x) = { x * 2 }\n"),
        ],
    );
    assert_eq!(logged.text(None), "Results 2 4 7");
    // f(1), g(2), h(3) and the g(3) that h makes.
    assert_eq!(logged.calls(), 4);

    // Editing g's body re-runs the calls of g and of h, which captures g,
    // but not the call of f.
    let lib = logged.world.source("lib.fol").unwrap();
    let at = lib.text().find("x * 2").unwrap() + 4;
    logged
        .world
        .edit_source("lib.fol", at..at + 1, "3")
        .unwrap();
    assert_eq!(logged.text(None), "Results 2 6 10");
    assert_eq!(logged.calls(), 3);

    // Editing f's body re-runs only the call of f.
    let at = logged
        .world
        .source("lib.fol")
        .unwrap()
        .text()
        .find("x + 1")
        .unwrap()
        + 4;
    logged
        .world
        .edit_source("lib.fol", at..at + 1, "5")
        .unwrap();
    assert_eq!(logged.text(None), "Results 6 6 10");
    assert_eq!(logged.calls(), 1);

    // Editing text in the document re-evaluates it, but every call is
    // reused.
    let at = logged
        .world
        .source("main.fol")
        .unwrap()
        .text()
        .find("Results")
        .unwrap();
    logged
        .world
        .edit_source("main.fol", at..at + 7, "Answers")
        .unwrap();
    assert_eq!(logged.text(None), "Answers 6 6 10");
    let executed = logged.take();
    assert_eq!(executed.get("call_closure"), None, "{executed:?}");
    assert_eq!(executed.get("eval_file"), Some(&1), "{executed:?}");

    // Compiling again without an edit runs nothing.
    logged.text(None);
    assert_eq!(logged.take(), BTreeMap::new());
}

#[test]
fn a_library_imported_from_two_depths_is_evaluated_once() {
    // `lib` is imported by the entry file and by `mid`, which the entry
    // file imports: at depths 1 and 2.
    let logged = Logged::new(
        MANIFEST,
        &[
            (
                "main.fol",
                "#import \"mid.fol\": twice\n#import \"lib.fol\": double\n\
                 #twice(1) #double(5)\n",
            ),
            (
                "mid.fol",
                "#import \"lib.fol\": double\n#let twice(x) = double(double(x))\n",
            ),
            ("lib.fol", "#let double(x) = x * 2\n"),
        ],
    );
    assert_eq!(logged.text(None), "4 10");
    let executed = logged.take();
    assert_eq!(executed.get("eval_file"), Some(&3), "{executed:?}");
}

#[test]
fn the_same_call_at_two_sites_is_evaluated_once() {
    // Two sites in the entry file, and one in a file it imports, which
    // evaluates at a greater depth.
    let logged = Logged::new(
        MANIFEST,
        &[
            (
                "main.fol",
                "#import \"lib.fol\": double, four\n#double(2) #double(2) #four\n",
            ),
            ("lib.fol", "#let double(x) = x * 2\n#let four = double(2)\n"),
        ],
    );
    assert_eq!(logged.text(None), "4 4 4");
    assert_eq!(logged.calls(), 1);

    // An error still points at the site that made it.
    let report = errors("#let f(x) = x\n#f(1)\n#f(1, 2)\n");
    assert!(report.contains("unexpected argument"), "{report}");
    assert!(report.contains("main.fol:3:7"), "{report}");

    // Arguments taken by a sink keep their spans: an error about them
    // points at the call that passed them.
    let report = errors("#let f(..a) = a\n#let g(x) = x\n#g(..f(1))\n#g(..f(1, 2))\n");
    assert!(report.contains("main.fol:4:"), "{report}");
    assert!(!report.contains("main.fol:3:"), "{report}");
}

#[test]
fn calls_near_the_depth_limit_are_exact_at_any_depth() {
    // `down(n)` recurses n calls deep. A call that fits at one depth is
    // reused there, and the same call from a deeper import fails where the
    // limit is reached, as it would without memoisation.
    let main = "#import \"a.fol\": r\n#let down(n) = if n == 0 { 0 } else { down(n - 1) + 1 }\n\
                #down(60) #r\n";
    let (repr, messages) = partial(&[
        ("main.fol", main),
        ("a.fol", "#import \"b.fol\": r\n"),
        ("b.fol", "#import \"c.fol\": r\n"),
        ("c.fol", "#import \"d.fol\": r\n"),
        (
            "d.fol",
            "#let down(n) = if n == 0 { 0 } else { down(n - 1) + 1 }\n#let r = down(60)\n",
        ),
    ]);
    assert!(
        repr.starts_with("[script-number(value: \"60\", body: [\"60\"])"),
        "{repr}"
    );
    assert_eq!(
        messages,
        ["error: calls and imports are nested more than 64 deep"],
        "{repr}"
    );

    // At depth 1 the library's call reaches an error the limit stops it
    // from reaching at its real depth. That evaluation is not used, and
    // its error is not reported.
    let (_, messages) = partial(&[
        ("main.fol", "#import \"a.fol\": r\n"),
        ("a.fol", "#import \"b.fol\": r\n"),
        ("b.fol", "#import \"c.fol\": r\n"),
        ("c.fol", "#import \"d.fol\": r\n"),
        (
            "d.fol",
            "#let down(n) = if n == 0 { nope } else { down(n - 1) }\n#let r = down(62)\n",
        ),
    ]);
    assert_eq!(
        messages,
        ["error: calls and imports are nested more than 64 deep"]
    );
}

#[test]
fn an_error_brought_by_many_imports_is_kept_once() {
    // Each file imports the next one twice, so the last one's error is
    // reached along 2^18 paths. It is kept once at each file, not once per
    // path.
    let mut files: Vec<(String, String)> = (0..18)
        .map(|i| {
            let path = if i == 0 {
                "main.fol".to_owned()
            } else {
                format!("f{i}.fol")
            };
            let next = format!("f{}.fol", i + 1);
            (
                path,
                format!("#import \"{next}\": x\n#import \"{next}\": y\n"),
            )
        })
        .collect();
    files.push((
        "f18.fol".into(),
        "#let x = 1\n#let y = 2\n#(1 + \"a\")\n".into(),
    ));
    let (send, receive) = std::sync::mpsc::channel();
    std::thread::spawn(move || {
        let files: Vec<(&str, &str)> = files
            .iter()
            .map(|(p, t)| (p.as_str(), t.as_str()))
            .collect();
        send.send(partial(&files).1)
    });
    let messages = receive
        .recv_timeout(std::time::Duration::from_secs(30))
        .expect("evaluation finishes in time");
    assert_eq!(messages, ["error: cannot add an int and a str"]);
}

#[test]
fn only_code_that_reads_the_variant_is_evaluated_per_variant() {
    let logged = Logged::new(
        VARIANTS,
        &[
            (
                "main.fol",
                "#import \"lib.fol\": shared, per\n#shared(1) #per(1)\n",
            ),
            (
                "lib.fol",
                "#let shared(x) = { x + 1 }\n\
                 #let per(x) = { if variant == \"exam\" [E#x] else [M#x] }\n",
            ),
        ],
    );
    assert_eq!(logged.text(Some("exam")), "2 E1");
    logged.take();

    // The mark scheme reuses the library file and the call that does not
    // read `variant`, and evaluates again only the call that does, and the
    // file that makes it.
    assert_eq!(logged.text(Some("markscheme")), "2 M1");
    let executed = logged.take();
    assert_eq!(executed.get("call_closure"), Some(&1), "{executed:?}");
    assert_eq!(executed.get("eval_file"), Some(&1), "{executed:?}");

    // `variant` is `none` in a project without variants.
    assert_eq!(text("#repr(variant)"), "none");
}

// ---- Sandbox ----

#[test]
fn scripts_read_only_project_files() {
    let logged = Logged::new(
        MANIFEST,
        &[
            (
                "main.fol",
                "#import \"q/bank.fol\": first\n#read(\"/data/note.txt\") #first\n",
            ),
            (
                "q/bank.fol",
                "#let first = json(\"../data/bank.json\").questions.at(0).marks\n",
            ),
            ("data/note.txt", "Hello"),
            ("data/bank.json", "{\"questions\": [{\"marks\": 3}]}"),
        ],
    );
    assert_eq!(logged.text(None), "Hello 3");

    assert_eq!(
        messages("#read(\"../../etc/passwd\")"),
        ["error: `../../etc/passwd` is not a path in the project"]
    );
    // A path from the root means the project's root.
    assert_eq!(
        messages("#read(\"/etc/passwd\")"),
        ["error: file `etc/passwd` not found"]
    );
}

#[test]
fn data_files() {
    let logged = Logged::new(
        MANIFEST,
        &[
            (
                "main.fol",
                "#let t = toml(\"d.toml\")\n#let rows = csv(\"d.csv\")\n\
                 #t.title #t.list.len() #t.date.year #rows.len() #rows.at(1).at(1)\n",
            ),
            (
                "d.toml",
                "title = \"Mechanics\"\nlist = [1, 2_000, 3.5]\ndate = 2026-11-24\n",
            ),
            ("d.csv", "name,mark\nAda,\"7, of 8\"\n"),
        ],
    );
    assert_eq!(logged.text(None), "Mechanics 3 2026 2 7, of 8");
    assert_eq!(
        messages("#json(\"main.fol\")")[0],
        "error: the file is not valid JSON: expected value (line 1, column 1)"
    );
    // Errors in a data file say where in it they are.
    let logged = Logged::new(
        MANIFEST,
        &[
            ("main.fol", "#toml(\"d.toml\")\n#yaml(\"d.yaml\")\n"),
            ("d.toml", "a = 1\nb = \n"),
            ("d.yaml", "questions:\n  - text: A ball\n  marks: 3\n"),
        ],
    );
    let compiled = folio::compile(&logged.world, Target::Pdf, None).unwrap();
    let errors: Vec<_> = compiled
        .diagnostics
        .iter()
        .filter(|d| d.is_error())
        .map(|d| d.message.as_str())
        .collect();
    assert_eq!(errors.len(), 2, "{errors:?}");
    assert!(
        errors[0].starts_with("the file is not valid TOML: ")
            && errors[0].ends_with("(line 2, column 5)"),
        "{errors:?}"
    );
    assert!(
        errors[1].starts_with("the file is not valid YAML: ")
            && errors[1].contains("(line 3, column "),
        "{errors:?}"
    );
    // Each points into its data file too, which the terminal shows, and so
    // does a snapshot taken after the build.
    let errors: Vec<_> = compiled
        .diagnostics
        .iter()
        .filter(|d| d.is_error())
        .cloned()
        .collect();
    for (error, path) in errors.iter().zip(["d.toml", "d.yaml"]) {
        let place = diag::locate(&logged.world, error.related[0].span).unwrap();
        assert_eq!(place.path, path);
    }
    let text = diag::render(&logged.world, &errors, false);
    assert!(text.contains("b = "), "{text}");
    assert!(text.contains("here in the file"), "{text}");
    let snapshot = logged.world.snapshot();
    assert_eq!(diag::render(&snapshot, &errors, false), text);
}

/// A YAML file whose aliases repeat each other counts as the items it
/// stands for against the memory limit.
#[test]
fn yaml_aliases_count_against_the_memory_limit() {
    let mut laughs = String::from("a0: &a0 [x, x, x, x, x, x, x, x, x, x]\n");
    for i in 1..9 {
        let refs = vec![format!("*a{}", i - 1); 10].join(", ");
        laughs.push_str(&format!("a{i}: &a{i} [{refs}]\n"));
    }
    let logged = Logged::new(
        MANIFEST,
        &[
            ("main.fol", "#yaml(\"l.yaml\").len()\n"),
            ("l.yaml", &laughs),
        ],
    );
    let compiled = folio::compile(&logged.world, Target::Pdf, None).unwrap();
    assert!(
        compiled
            .diagnostics
            .iter()
            .any(|d| d.is_error() && d.message.contains("memory")),
        "{:?}",
        compiled.diagnostics
    );
}

/// A question bank in a data file drives generated content; an edit to
/// the file evaluates again only the calls whose arguments changed, and
/// not the files that do not read it (SPEC §4.4, §2.3).
#[test]
fn an_edit_to_a_question_bank_reevaluates_only_what_depends_on_it() {
    let mut logged = Logged::new(
        MANIFEST,
        &[
            (
                "main.fol",
                "#import \"card.fol\": card\n\
                 #for q in yaml(\"bank.yaml\").questions [#card(q.text, q.marks) ]\n\
                 #include \"intro.fol\"\n",
            ),
            ("card.fol", "#let card(text, marks) = [#text (#marks)]\n"),
            ("intro.fol", "#let n = 2\nIntro #n.\n"),
            (
                "bank.yaml",
                "questions:\n  - {text: A ball is thrown., marks: 3}\n  - {text: A car brakes., marks: 4}\n",
            ),
        ],
    );
    assert_eq!(
        logged.text(None),
        "A ball is thrown. (3) A car brakes. (4) Intro 2."
    );
    logged.take();
    logged
        .world
        .set_file(
            "bank.yaml",
            b"questions:\n  - {text: A ball is thrown., marks: 3}\n  - {text: A car stops., marks: 4}\n"
                .to_vec(),
        )
        .unwrap();
    assert_eq!(
        logged.text(None),
        "A ball is thrown. (3) A car stops. (4) Intro 2."
    );
    let executed = logged.take();
    // The file that reads the bank, and the one call with new arguments.
    assert_eq!(executed.get("call_closure"), Some(&1), "{executed:?}");
    assert_eq!(executed.get("eval_file"), Some(&1), "{executed:?}");
}

#[test]
fn today_comes_from_the_manifest_or_the_host() {
    assert_eq!(messages("#today"), ["error: no date is set for `today`"]);
    let manifest = format!("{MANIFEST}today = 2026-11-24\n");
    let mut logged = Logged::new(
        &manifest,
        &[("main.fol", "#today.display(\"iso\") #today.year")],
    );
    assert_eq!(logged.text(None), "2026-11-24 2026");
    logged.world.set_today(Some(Date {
        year: 2027,
        month: 1,
        day: 5,
    }));
    assert_eq!(logged.text(None), "2027-01-05 2027");
}

/// A date shown in markup, and `display()` without a form, write its long
/// form in the document's language; `display` takes the named forms and
/// patterns (SPEC §4.4, D-594-1).
#[test]
fn dates_are_shown_in_the_document_language() {
    let main = "Today is #today. #today.display() \
        | #today.display(\"numeric\") | #today.display(\"iso\") \
        | #today.display(\"[month-alone] [year]\") | #today.display(\"[[[dd]]\")";
    let english = format!("{MANIFEST}today = 2026-11-24\n");
    assert_eq!(
        Logged::new(&english, &[("main.fol", main)]).text(None),
        "Today is 24 November 2026. 24 November 2026 | 24/11/2026 | 2026-11-24 \
         | November 2026 | [24]"
    );
    let polish = format!("{MANIFEST}lang = \"pl\"\ntoday = 2026-11-24\n");
    assert_eq!(
        Logged::new(&polish, &[("main.fol", main)]).text(None),
        "Today is 24 listopada 2026. 24 listopada 2026 | 24.11.2026 | 2026-11-24 \
         | listopad 2026 | [24]"
    );
    // A cell of a grid's rows shows a date as markup does.
    assert_eq!(
        Logged::new(&polish, &[("main.fol", "#grid(rows: ((today,),))")]).text(None),
        "24 listopada 2026"
    );
    // A no-break space keeps the day with its month.
    let shown = Logged::new(&polish, &[("main.fol", "#today")]).content(None);
    assert_eq!(shown.plain_text(), "24\u{a0}listopada 2026");
}

#[test]
fn date_forms_and_patterns_are_checked() {
    let manifest = format!("{MANIFEST}today = 2026-11-24\n");
    let messages = |main: &str| {
        Logged::new(&manifest, &[("main.fol", main)])
            .errors()
            .lines()
            .map(str::trim_start)
            .filter(|l| l.starts_with("error") || l.starts_with("= hint"))
            .map(str::to_owned)
            .collect::<Vec<_>>()
    };
    assert_eq!(
        messages("#today.display(\"short\")"),
        [
            "error: `short` is not a form of a date",
            "= hint: write one of `\"long\"`, `\"numeric\"`, `\"iso\"`, or a pattern such as \
             `\"[day] [month] [year]\"`"
        ]
    );
    assert_eq!(
        messages("#today.display(\"[weekday]\")")[0],
        "error: `[weekday]` is not a field of a date"
    );
    assert_eq!(
        messages("#today.display(\"Due: []\")")[0],
        "error: `[]` is not a field of a date"
    );
    assert_eq!(
        messages(&format!("#today.display(\"[{}]\")", "x".repeat(40)))[0],
        format!("error: `[{}…]` is not a field of a date", "x".repeat(32))
    );
    assert_eq!(
        messages("#today.display(\"[day\")")[0],
        "error: a `[` in the pattern is not closed"
    );
    assert_eq!(
        messages("#today.display(3)")[0],
        "error: expected a string, found an int"
    );
}

// ---- Limits ----

fn limited(limits: Limits, files: &[(&str, &str)]) -> Logged {
    Logged::with(World::builder().limits(limits), MANIFEST, files)
}

const SMALL: Limits = Limits {
    steps: 10_000,
    memory: 1024 * 1024,
    depth: 20,
};

#[test]
fn steps_are_limited() {
    let logged = limited(SMALL, &[("main.fol", "#while true {}\n")]);
    assert_eq!(
        logged.errors(),
        "\
error: evaluation exceeded the limit of 10000 steps
  ┌─ main.fol:1:2
  │
1 │ #while true {}
  │  ^^^^^^^^^^^^^
  │
  = hint: check for a loop that does not end

"
    );

    // The default limit stops a loop that does not end, too.
    let errors = errors("#{ let i = 0; while true { i += 1 } }");
    assert!(errors.contains("exceeded the limit of"), "{errors}");
}

#[test]
fn step_counts_do_not_depend_on_memoisation() {
    // One call of `work` takes about 3,000 steps: it fits in the limit, two
    // with different arguments do not. A call made again with the same
    // arguments is reused and costs nothing more (D-595-1).
    let work = "#let work(k) = { let n = 0; for i in range(1000) { n += i }; n + k }\n";
    let once = format!("{work}#work(0)\n");
    let twice = format!("{work}#work(0) #work(1)\n");
    let again = format!("{work}#work(0) #work(0)\n");
    let limits = Limits {
        steps: 5_000,
        ..SMALL
    };

    let cold = limited(limits, &[("main.fol", &twice)]).errors();
    assert!(cold.contains("exceeded the limit of 5000 steps"), "{cold}");
    assert_eq!(
        limited(limits, &[("main.fol", &again)]).text(None),
        "499 500 499 500"
    );

    // The counts are the same whatever the memo tables hold.
    let mut warm = limited(limits, &[("main.fol", &once)]);
    assert_eq!(warm.text(None), "499 500");
    warm.world.set_source("main.fol", &twice).unwrap();
    assert_eq!(warm.errors(), cold);
    let mut warm = limited(
        limits,
        &[("main.fol", &twice.replace("work(1)", "work(2)"))],
    );
    assert!(warm.errors().contains("steps"));
    warm.world.set_source("main.fol", &again).unwrap();
    assert_eq!(warm.text(None), "499 500 499 500");
}

#[test]
fn reused_calls_cost_nothing_more_and_calls_have_their_own_limit() {
    // Only 31 calls of `fib` differ; the rest are reused (#595).
    let main = "#let fib(n) = if n < 2 { n } else { fib(n - 1) + fib(n - 2) }\n\
                #str(fib(30))\n";
    assert_eq!(quick_text(main, 60), "832040");
    // A function of a large array called many times with the same
    // arguments counts its calls once.
    let main = "#let data = range(5000).map(i => (i, 2 * i))\n\
                #let col(j) = data.map(r => r.at(j))\n\
                #let total = 0\n\
                #for k in range(100) { total += col(1).len() }\n#str(total)\n";
    assert_eq!(quick_text(main, 60), "500000");
    // Distinct calls are limited, one per 2 KiB of the memory limit, with a
    // message of their own.
    let main = "#let f(x) = x\n#for i in range(2000) { let _ = f(i) }\n";
    let errors = limited(SMALL, &[("main.fol", main)]).errors();
    assert!(
        errors.starts_with("error: evaluation made more than 512 different calls"),
        "{errors}"
    );
    assert!(!errors.contains("memory"), "{errors}");
}

#[test]
fn memory_is_limited() {
    let logged = limited(
        SMALL,
        &[("main.fol", "#{ let s = \"x\"; while true { s += s } }\n")],
    );
    let errors = logged.errors();
    assert!(
        errors.starts_with("error: evaluation exceeded the memory limit of 1 MiB"),
        "{errors}"
    );

    // A repetition is counted before it allocates.
    let logged = limited(SMALL, &[("main.fol", "#(\"x\" * 1000000000)\n")]);
    assert!(logged.errors().contains("memory limit"));
    let logged = limited(SMALL, &[("main.fol", "#range(1000000000).len()\n")]);
    assert!(logged.errors().contains("memory limit"));
}

#[test]
fn a_variable_reassigned_its_own_sum_grows_in_place() {
    // `s = s + t` extends the variable as `s += t` does, and counts only
    // what it adds, so building a value in a loop is linear (#625).
    let main = "#let t = \"ab\" * 16384\n#let s = \"\"\n\
                #for i in range(256) { s = s + t }\n#str(s.len())\n";
    assert_eq!(quick_text(main, 60), "8388608");
    let main = "#let s = \"x\" * 100\n#for i in range(20) { s = s + s }\n#str(s.len())\n";
    assert_eq!(quick_text(main, 60), "104857600");
    // Accumulating an array item by item stays within the default limits
    // (#373).
    let main =
        "#let a = ()\n#for i in range(10000) { a = a + (i,) }\n#str(a.len()) #str(a.at(9999))\n";
    assert_eq!(quick_text(main, 60), "10000 9999");
    // Content and dictionaries too.
    assert_eq!(
        text("#let c = [a]\n#{ c = c + [b] }\n#let d = (x: 1)\n#{ d = d + (y: 2) }\n#c #d.y"),
        "ab 2"
    );
    // A value another variable shares is copied, and the other keeps its
    // value.
    assert_eq!(
        text("#let a = (1,)\n#let b = a\n#{ a = a + (2,) }\n#a.len() #b.len()"),
        "2 1"
    );
    // The variable is read before the right operand: if evaluating it
    // changes the variable, the sum is of the value read.
    assert_eq!(
        text("#let s = \"ab\" * 10\n#{ s = s + { s = \"z\"; \"q\" } }\n#s.len()"),
        "21"
    );
    assert_eq!(
        text("#let a = (1, 2)\n#{ a = a + { a.push(3); (4,) } }\n#a.len()"),
        "3"
    );
    // A sum that fails leaves the variable as it was.
    let (repr, messages) = partial(&[("main.fol", "#let s = \"ab\"\n#{ s = s + 1 }\n#s\n")]);
    assert_eq!(messages, ["error: cannot add a str and an int"]);
    assert!(repr.contains("\"ab\""), "{repr}");
}

/// [`SMALL`] memory with steps enough for loops of thousands.
const SMALL_MEMORY: Limits = Limits {
    steps: 1_000_000,
    memory: 1024 * 1024,
    depth: 20,
};

#[test]
fn extending_a_shared_variable_counts_the_copy() {
    // `s += t` copies `s` where another value shares it, here the items
    // of `keep`, and counts the copy (#677, D-677-1).
    for grow in ["s += \"x\"", "s = s + \"x\"", "s += (\"x\")"] {
        let main = format!(
            "#let s = \"ab\" * 1000\n#let keep = ()\n\
             #for i in range(3000) {{ keep.push(s); {grow} }}\n"
        );
        let errors = limited(SMALL_MEMORY, &[("main.fol", &main)]).errors();
        assert!(
            errors.starts_with("error: evaluation exceeded the memory limit of 1 MiB"),
            "{grow}: {errors}"
        );
    }
    // Arrays, content and a value a closure captures too.
    for (start, keep, grow) in [
        ("range(1000)", "keep.push(a)", "a += (1,)"),
        ("[x] * 1000", "keep.push(a)", "a += [y]"),
        (
            "range(1000)",
            "let f() = a.len()\n keep.push(f)",
            "a += (1,)",
        ),
        ("range(1000)", "let b = a\n keep.push(b)", "a = a + (1,)"),
    ] {
        let main = format!(
            "#let a = {start}\n#let keep = ()\n\
             #for i in range(3000) {{ {keep}\n {grow} }}\n"
        );
        let errors = limited(SMALL_MEMORY, &[("main.fol", &main)]).errors();
        assert!(errors.contains("memory limit"), "{keep}: {errors}");
    }
    // A variable that holds its value alone grows in place and counts
    // only what it adds, though it is compared, measured and searched on
    // the way: 500 KB built from 5,000 pieces stays within 1 MiB.
    let main = "#let t = \"abcd\" * 25\n#let s = \"\"\n\
                #for i in range(5000) { if s.len() > 0 and s != t and not (\"q\" in s) { s += t } else { s += t } }\n\
                #str(s.len())\n";
    assert_eq!(
        limited(SMALL_MEMORY, &[("main.fol", main)]).text(None),
        "500000"
    );
    let main = "#let a = ()\n#for i in range(5000) { a = a + (i,); if a.len() == 0 { } }\n\
                #str(a.len())\n";
    assert_eq!(
        limited(SMALL_MEMORY, &[("main.fol", main)]).text(None),
        "5000"
    );
    // Reading an item, a field or the items of a loop keeps no copy of the
    // variable read: 4,000 items added one by one stay within 1 MiB.
    let main = "#let a = (\"ab\",)\n#let d = (x: \"q\", y: (1,))\n\
                #for i in range(2000) { if a.last() == \"z\" or a.at(0) == \"z\" or d.x == \"z\" { }\n a += (str(i),) }\n\
                #for x in a { }\n\
                #for i in range(2000) { a += (\"y\",) }\n#str(a.len())\n";
    assert_eq!(
        limited(SMALL_MEMORY, &[("main.fol", main)]).text(None),
        "4001"
    );
    // So does passing it to a library function that answers something
    // else; one that answers it, or wraps it, keeps it.
    let main = "#let t = \"abcd\" * 25\n#let s = \"\"\n\
                #for i in range(5000) { if type(s) == type(t) { s += t } }\n\
                #str(s.len())\n";
    assert_eq!(
        limited(SMALL_MEMORY, &[("main.fol", main)]).text(None),
        "500000"
    );
    let main = "#let s = \"\"\n#(s += \"ab\" * 1000)\n#let keep = ()\n\
                #for i in range(3000) { keep.push(str(s)); s += \"x\" }\n";
    let errors = limited(SMALL_MEMORY, &[("main.fol", main)]).errors();
    assert!(errors.contains("memory limit"), "{errors}");
    // A value read without keeping it is still held while the other
    // operand, the method's arguments or the loop's body run: extending
    // the variable meanwhile copies it and counts the copy.
    for read in [
        "if s == { s += \"x\"; none } { }",
        "if s.contains({ s += \"x\"; \"q\" }) { }",
        "s = s + { s += \"x\"; \"\" }",
    ] {
        let main = format!(
            "#let s = \"\"\n#(s += \"ab\" * 1000)\n\
             #for i in range(3000) {{ {read} }}\n"
        );
        let errors = limited(SMALL_MEMORY, &[("main.fol", &main)]).errors();
        assert!(errors.contains("memory limit"), "{read}: {errors}");
    }
    let main = "#let a = ()\n#(a += range(2000))\n\
                #for x in range(1) { for y in a { a += (y,) } }\n";
    let errors = limited(SMALL_MEMORY, &[("main.fol", main)]).errors();
    assert!(errors.contains("memory limit"), "{errors}");
    // Once the copy is made, the variable holds it alone again: one copy,
    // counted once, after the last read.
    let main = "#let s = \"ab\" * 100000\n#let keep = (s,)\n\
                #for i in range(5000) { s += \"x\" }\n#str(s.len())\n";
    assert_eq!(
        limited(SMALL_MEMORY, &[("main.fol", main)]).text(None),
        "205000"
    );
}

#[test]
fn a_sum_that_copies_a_shared_operand_counts_the_copy() {
    // `a + ()` copies `a`, which the variable still holds, so keeping the
    // copies reaches the memory limit (#373).
    let main = "#let a = range(2000)\n#let b = ()\n\
                #for i in range(3000) { b.push(a + ()) }\n";
    let errors = limited(SMALL, &[("main.fol", main)]).errors();
    assert!(
        errors.starts_with("error: evaluation exceeded the memory limit of 1 MiB"),
        "{errors}"
    );
    // `sum` extends its running total in place and counts what it adds.
    let main = "#let a = (\"ab\" * 8,) * 10000\n#str(a.sum().len())\n";
    assert_eq!(limited(SMALL, &[("main.fol", main)]).text(None), "160000");
    // Its first item may be shared, and the first sum counts its copy.
    let main = "#let a = range(2000)\n#let b = ()\n\
                #for i in range(3000) { b.push((a, (0,)).sum()) }\n";
    let errors = limited(SMALL, &[("main.fol", main)]).errors();
    assert!(errors.contains("memory limit"), "{errors}");
}

/// A call hashes and compares a long string once however often its
/// arguments hold it, in each kind of value that can (#1802, D-1802-1).
/// Read once per item, each of these is tens of gigabytes.
#[test]
fn a_call_reads_a_shared_long_string_once() {
    for value in [
        "(s,) * 60000",
        "((s,),) * 60000",
        "((k: s),) * 60000",
        "([#s],) * 60000",
        "([*#s*],) * 60000",
        "{ let d = (:); d.insert(s, 1); (d,) * 60000 }",
        "{ let d = (:); for i in range(20000) { d.insert(str(i), s) }; d }",
        "[#s] * 60000",
        "([#strong(id: s)[a]],) * 60000",
    ] {
        // Made twice, so that the second call compares its arguments with
        // the first's.
        let main = format!(
            "#let s = \"x\" * 1000000\n#let g(x) = 1\n#let make(n) = {value}\n\
             #g(make(1))#g(make(2))#(make(1) == make(2))\n"
        );
        assert_eq!(text(&main), "11true", "{value}");
    }
    // A loop tells its items apart without reading each in full.
    let main = "#let s = \"x\" * 1000000\n#let n = 0\n\
                #for x in (s,) * 60000 { n += 1 }\n#str(n)\n";
    assert_eq!(text(main), "60000");
    // Long strings that differ at their ends are still different.
    let main = "#let s = \"x\" * 5000\n#let g(x) = x.at(1).slice(5000)\n\
                #g((s, s + \"a\")) #g((s, s + \"b\"))\n";
    assert_eq!(text(main), "a b");
}

/// An evaluation reads a long string once however many calls and closures
/// hold it (#1838, D-1838-1). Read once per call, each of these is a
/// hundred gigabytes.
#[test]
fn many_calls_read_a_long_string_once() {
    for call in [
        "g(s, i)",
        "g((s, i), 0)",
        "g((k: s), i)",
        "h(s, i)",
        "{ let c() = s.len() + i; c() }",
        "{ let c(x: s) = i; c() }",
    ] {
        // The second loop reads the variant, so the file is evaluated again
        // with a string of its own, whose calls the first's memos answer.
        let main = format!(
            "#let s = \"x\" * 10000000\n#let g(x, i) = 1\n\
             #let h(x, i) = {{ for y in (x,) {{ g(y, i) }} }}\n#let n = 0\n\
             #for i in range(5000) {{ let y = {call}; n += 1 }}\n\
             #let v = variant\n#str(n)\n"
        );
        assert_eq!(text(&main), "5000", "{call}");
    }
    // Strings that differ at their ends, and one that a sum extends after a
    // call read it, are still told apart.
    let main = "#let s = \"x\" * 5000\n#let g(x) = x.slice(5000)\n\
                #let t = s + \"a\"\n#g(t)#(t += \"b\")#g(t)#g(s + \"c\")#g(t)\n";
    assert_eq!(text(main), "aabcab");
}

#[test]
fn joining_strings_counts_and_writes_the_whole_string() {
    assert_eq!(
        text(
            "#((\"a\", \"b\", \"c\").join(\", \")) #((\"a\", \"b\").join()) #((\"a\",).join(\"-\"))"
        ),
        "a, b, c ab a"
    );
    // Items that are not all strings join as before.
    assert_eq!(text("#((\"a\", [b]).join(\"-\"))"), "a-b");
    let main = "#let a = (\"ab\",) * 400000\n#a.join(\",\").len()\n";
    let errors = limited(SMALL, &[("main.fol", main)]).errors();
    assert!(errors.contains("memory limit"), "{errors}");
}

#[test]
fn a_representation_longer_than_its_limit_is_an_error() {
    // A value that holds one part many times has a representation far
    // longer than its memory; writing it stops at 16 MiB (#625).
    let main = "#let a = (1,)\n#for i in range(60) { a = (a, a) }\n#repr(a).len()\n";
    let messages = messages(main);
    assert_eq!(
        messages,
        ["error: the representation of this value is longer than 16 MiB"]
    );
    // Below the limit, it is written.
    let main = "#let a = (1,)\n#for i in range(10) { a = (a, a) }\n#(repr(a).len() > 0)\n";
    assert_eq!(text(main), "true");
}

#[test]
fn recursion_is_limited_and_points_at_the_call() {
    let logged = limited(SMALL, &[("main.fol", "#let f(n) = f(n + 1)\n#f(0)\n")]);
    assert_eq!(
        logged.errors(),
        "\
error: calls and imports are nested more than 20 deep
  ┌─ main.fol:1:13
  │
1 │ #let f(n) = f(n + 1)
  │             ^^^^^^^^
  │             │
  │             in this call of `f`
2 │ #f(0)
  │  ---- in this call of `f`
  │
  = hint: check for a function that calls itself without end

"
    );

    // A call that repeats its own arguments is not a query cycle: the depth
    // is part of the key.
    let logged = limited(SMALL, &[("main.fol", "#let f() = f()\n#f()\n")]);
    assert!(logged.errors().contains("nested more than 20 deep"));

    // With the default limits, deep recursion stops at the limit.
    let errors = errors("#let f(n) = if n == 0 { 0 } else { 1 + f(n - 1) }\n#f(100000)\n");
    assert!(errors.contains("nested more than 64 deep"), "{errors}");
}

#[test]
fn deep_expressions_in_deep_calls_do_not_exhaust_the_stack() {
    // Each call nests 200 expressions, the most the parser allows is 256,
    // and the calls nest to the default limit. The evaluator grows its stack
    // instead of overflowing a thread's small one.
    let nested = format!("{}f(n - 1){}", "(".repeat(200), ")".repeat(200));
    let main = format!("#let f(n) = if n == 0 {{ 0 }} else {{ {nested} }}\n#f(60)\n");
    let text = std::thread::Builder::new()
        .stack_size(2 * 1024 * 1024)
        .spawn(move || Logged::new(MANIFEST, &[("main.fol", &main)]).text(None))
        .unwrap()
        .join()
        .unwrap();
    assert_eq!(text, "0");
}

/// The text of `main`, which must finish within a time no exponential or
/// quadratic evaluation of it would.
fn quick_text(main: &str, seconds: u64) -> String {
    let main = main.to_owned();
    let (send, receive) = std::sync::mpsc::channel();
    std::thread::spawn(move || send.send(text(&main)));
    receive
        .recv_timeout(std::time::Duration::from_secs(seconds))
        .expect("evaluation finishes in time")
}

#[test]
fn values_that_share_parts_are_hashed_and_compared_once_per_part() {
    // Each loop doubles a value by holding it twice, which makes a tree of
    // 2^60 nodes from 60 distinct ones. A call hashes its arguments, and
    // `==` compares two such values built apart.
    let cases = [
        "#let a = (1,)\n#for i in range(60) { a = (a, a) }\n#f(a)",
        "#let a = (x: 1)\n#for i in range(60) { a = (x: a, y: a) }\n#f(a)",
        "#let a = sink()\n#for i in range(60) { a = sink(a, a) }\n#f(a)",
        "#let g = strong\n#for i in range(45) { g = g.with(g) }\n#f(g)",
        "#let c = [x]\n#for i in range(60) { c = strong(c) + strong(c) }\n#f(c)",
        "#let a = (1,)\n#for i in range(60) { a = (a, a) }\n#let g() = a\n#f(g)",
    ];
    for case in cases {
        let main = format!("#let f(x) = 1\n#let sink(..a) = a\n{case}\n");
        assert_eq!(quick_text(&main, 30), "1", "{case}");
    }
    let compare = |init_a: &str, init_b: &str, wrap: &str| {
        let main = format!(
            "#let a = {init_a}\n#let b = {init_b}\n\
             #for i in range(60) {{ a = {wa}; b = {wb} }}\n#(a == b)\n",
            wa = wrap.replace('v', "a"),
            wb = wrap.replace('v', "b"),
        );
        quick_text(&main, 30)
    };
    assert_eq!(compare("(1,)", "(1,)", "(v, v)"), "true");
    assert_eq!(compare("(1,)", "(2,)", "(v, v)"), "false");
    // `==` compares `1` and `1.0` as equal, and content strictly.
    assert_eq!(compare("(1,)", "(1.0,)", "(x: v, y: v)"), "true");
    assert_eq!(compare("[x]", "[y]", "strong(v) + strong(v)"), "false");
    // Within one comparison, arrays found equal by `==` are not therefore
    // equal where content holds them, which compares them strictly. The
    // contents are made by one call site, so only the arrays differ.
    let main = "#let w(v) = strong(override: (x: v))[x]\n\
                #let a = ((1,), (1,))\n#let b = ((1.0,), (1.0,))\n\
                #(a == b) #(w(a) == w(a)) #((a, w(a)) == (b, w(b)))\n";
    assert_eq!(text(main), "true true false");
}

#[test]
fn changing_an_array_in_a_loop_takes_linear_time() {
    // The method's target is not held while the array changes in place,
    // which would copy all of it on every call.
    let main = "#let a = ()\n#for i in range(20000) { a.push((i,)) }\n\
                #while a.len() > 1 { let _ = a.pop() }\n\
                #let d = (:)\n#for i in range(20000) { d.insert(\"k\", (i,)) }\n\
                #a.len() #d.len()\n";
    assert_eq!(quick_text(main, 30), "1 1");
}

#[test]
fn removing_dictionary_keys_in_insertion_order_takes_linear_time() {
    // Removing the first key does not shift every key after it. The order
    // of the others stays visible after each removal and after re-insertion.
    let main = "#let d = (:)\n#for i in range(100000) { d.insert(str(i), i) }\n\
                #for i in range(99997) { let _ = d.remove(str(i)) }\n\
                #d.insert(\"99997\", 0)\n#d.insert(\"a\", 1)\n\
                #let _ = d.remove(\"99998\")\n#d.keys().join(\",\")\n";
    assert_eq!(quick_text(main, 30), "99997,99999,a");
}

// ---- Components ----

/// A component that provides one element, `question`.
#[derive(Debug)]
struct Exam(&'static str);

impl Component for Exam {
    fn manifest(&self) -> ComponentManifest {
        ComponentManifest::new(
            ComponentName::new(self.0).unwrap(),
            semver::Version::new(0, 0, 0),
            [Target::Pdf],
        )
    }

    fn declarations(&self) -> Declarations {
        let mut question = ElementSchema::new(Name::new("question").unwrap(), ElementKind::Block);
        question.fields = EcoVec::from([FieldDecl::required(
            Name::new("marks").unwrap(),
            FieldType::Int,
        )]);
        question.body = Body::Content(folio_component::ContentKind::Blocks);
        let mut declarations = Declarations::new();
        declarations.elements = EcoVec::from([question]);
        declarations
    }
}

#[test]
fn component_elements_make_instances() {
    let mut registry = Registry::new();
    registry.register(Exam("exam")).unwrap();
    let manifest = format!("{MANIFEST}\n[components]\nexam = {{}}\n");
    let logged = Logged::with(
        World::builder().components(registry),
        &manifest,
        &[(
            "main.fol",
            "#question(marks: 3, override@pptx: (space-before: 24pt))[Find $v$.] <q:1>\n\
             #exam.question(marks: 1)[Why?]\n",
        )],
    );
    let content = logged.content(None);
    assert_eq!(
        content.repr(),
        "[exam.question(marks: 3, \
         body: [\"Find\", space, math(block: false, tree: formula([v])), \".\"], \
         override@pptx: (space-before: 24.0pt)) <q:1>, space, \
         exam.question(marks: 1, body: [\"Why?\"]), space]"
    );
    let element = content.nodes()[0].clone();
    let folio::eval::Node::Element(element) = element else {
        panic!("not an element");
    };
    assert_eq!(element.field("marks"), Some(&Value::Int(3)));
    assert_eq!(element.label.as_deref(), Some("q:1"));
}

#[test]
fn element_calls_report_why_a_name_does_not_resolve() {
    let mut registry = Registry::new();
    registry.register(Exam("exam")).unwrap();
    registry.register(Exam("quiz")).unwrap();
    let manifest =
        format!("{MANIFEST}\n[components]\nexam = {{}}\nquiz = {{ version = \"0.0.0\" }}\n");
    let logged = Logged::with(
        World::builder().components(registry.clone()),
        &manifest,
        &[("main.fol", "#question(marks: 1)[A]\n")],
    );
    let errors = logged.errors();
    assert!(
        errors.starts_with(
            "error: element `question` is ambiguous: `exam` and `quiz` provide it; \
             qualify it with a namespace\n"
        ),
        "{errors}"
    );

    // Qualified, it resolves; a body given twice is an error.
    let logged = Logged::with(
        World::builder().components(registry),
        &manifest,
        &[("main.fol", "#quiz.question(marks: 1, body: [A])[B]\n")],
    );
    assert!(
        logged
            .errors()
            .starts_with("error: duplicate field `body`: it is given by name and as the body\n")
    );
}

/// A label after an inline formula in markup labels nothing, as one inside
/// it does (SPEC §8.1, D-700-1); one that ends a heading's line, an item's
/// first line or a cell labels that, and one after a display names it.
#[test]
fn a_label_after_an_inline_formula_labels_nothing() {
    let error = "error[math-misplaced]: a label on an inline formula labels nothing";
    let pairs = |list: &[(&str, &str)]| -> Vec<(String, String)> {
        list.iter()
            .map(|(a, b)| (a.to_string(), b.to_string()))
            .collect()
    };
    assert_eq!(messages("The speed $v$ <eq:v>\n"), [error]);
    assert_eq!(messages("The speed $v$ <eq:v> is high.\n"), [error]);
    assert_eq!(messages("#strong[$v$ <eq:v>]\n"), [error]);
    // At the end of an item's later line.
    assert_eq!(messages("- First\n  then $v$ <eq:v>\n"), [error]);
    let errors = errors("Some $v$ <eq:v>\n");
    assert!(errors.contains("math-misplaced"), "{errors}");
    assert!(errors.contains("make it a display"), "{errors}");
    // A display is named by it.
    assert_eq!(labels("$ v = s / t $ <eq:v>\n"), pairs(&[("math", "eq:v")]));
    // A heading, an item and a cell take a label that ends their line.
    assert_eq!(labels("= See $x$ <a>\n"), pairs(&[("heading", "a")]));
    assert_eq!(labels("- See $x$ <a>\n"), pairs(&[("list-item", "a")]));
    assert_eq!(
        labels("#grid[\n  | $x$ <a> | b |\n]\n"),
        pairs(&[("cell", "a")])
    );
}

/// Cases where Folio's markup follows Typst's silently (#599): a `;` after
/// an embedded call is text (D-599-1, where Folio differs from Typst), and
/// a number after `#`, an element shown rather than called and a body on
/// the line after a call draw warnings.
#[test]
fn silent_cases_from_typst() {
    let rendered = |main: &str| {
        let logged = Logged::new(MANIFEST, &[("main.fol", main)]);
        let compiled = folio::compile(&logged.world, Target::Pdf, None).unwrap();
        diag::render(&logged.world, &compiled.diagnostics, false)
    };
    let messages = |main: &str| -> Vec<String> {
        rendered(main)
            .lines()
            .filter(|l| l.starts_with("error") || l.starts_with("warning"))
            .map(str::to_owned)
            .collect()
    };
    // A semicolon after a call in markup is text; a statement still ends
    // at one.
    assert_eq!(text("#let x = 2; #x; then #(1 + 1);"), "2; then 2;");
    assert!(messages("#let x = 2; #x;").is_empty());
    // A number after `#` shows without its hash sign, with a warning.
    assert_eq!(
        messages("Question #1 costs #3.50."),
        [
            "warning: `#1` is a number, shown without its `#`",
            "warning: `#3.50` is a number, shown without its `#`"
        ]
    );
    let warned = rendered("Question #1 is done.");
    assert!(warned.contains("write `\\#1` for a hash sign"), "{warned}");
    // `#1.` is the float `1.`, which takes the full stop with it.
    let warned = rendered("Question #1.");
    assert!(
        warned.contains("the `.` after the digits is part of the number"),
        "{warned}"
    );
    assert!(messages("Question \\#1 and #(1).").is_empty());
    // An element shown rather than called, bare or written apart from its
    // arguments.
    let shown = "warning: `strong` is shown as text, not called";
    assert_eq!(messages("A #strong here."), [shown]);
    assert_eq!(messages("A #strong (delta: 300)[x] here."), [shown]);
    assert!(rendered("A #strong here.").contains("call it: `#strong[..]`"));
    // A body on the line after a call is text.
    assert!(messages("#heading(level: 2)\n[Body]\n").contains(
        &"warning: this `[` is text, not the body of the call on the line before".to_string()
    ));
    assert!(
        !messages("#heading(level: 2)[Body]\n[x]\n")
            .iter()
            .any(|m| m.contains("is text, not the body"))
    );
    // Bracketed text after a call that takes no body is text, as meant.
    assert!(messages("#let f(..args) = [ok]\n#f(1)\n[2] Jones\n").is_empty());
    // Numbers with units, and a `;` after code that shows nothing.
    assert_eq!(
        messages("A #50% share."),
        ["warning: `#50%` is a number, shown without its `#`"]
    );
    assert_eq!(
        messages("#let xs = ()\n#xs.push(1); done"),
        ["warning: this `;` is text, shown after the code before it"]
    );
    // An element reached through its component is named as written.
    assert!(rendered("A #calc.max here.").contains("`calc.max` is shown as text"));
}

/// A limit that a top-level item evaluated by its own query reaches on its
/// own is an error where it is reached in the item, as when the item is
/// evaluated in place (#622).
#[test]
fn a_limit_reached_in_a_top_level_item_points_inside_it() {
    let logged = limited(SMALL, &[("main.fol", "= Title #while true {}\n")]);
    let errors = logged.errors();
    assert!(errors.contains("main.fol:1:16"), "{errors}");
    assert!(
        errors.contains("exceeded the limit of 10000 steps"),
        "{errors}"
    );
}

/// A top-level heading or list item that imports binds for the rest of
/// the file, a wildcard import too, as its body opens no scope; and one
/// that fails gives the errors, hints and places it gives in place: an
/// equation's hint that names the script's hyphenated binding, an unknown
/// name's that names the file's variable, and a limit reached in a call
/// it makes (#622).
#[test]
fn top_level_items_keep_what_they_bind_and_the_hints_they_give() {
    let logged = Logged::with(
        World::builder(),
        MANIFEST,
        &[
            (
                "main.fol",
                "- Setup #import \"lib.fol\": *\n\nValue: #helper\n",
            ),
            ("lib.fol", "#let helper = [help]\n"),
        ],
    );
    assert!(logged.text(None).contains("help"));

    let inline = errors("#let range-of(a, b) = a * b\n\nRange: $num(range-of(3, 4))$\n");
    let item = errors("#let range-of(a, b) = a * b\n\n- Range: $num(range-of(3, 4))$\n");
    assert!(inline.contains("write `#range-of"), "{inline}");
    assert!(item.contains("write `#range-of"), "{item}");

    // An unknown name's hint names the file's variable it is close to.
    let typo = errors("#let helper = [x]\n\n= Intro #helpr\n");
    assert!(typo.contains("helper"), "{typo}");
    // A limit reached in a call an item makes is an error at the call.
    let call = limited(
        SMALL,
        &[(
            "main.fol",
            "= Title #{ let f() = { while true {} }; f() }\n",
        )],
    )
    .errors();
    assert!(call.contains("main.fol:1:41"), "{call}");
}

/// A top-level item that reads `variant` is evaluated for each variant,
/// and one whose syntax nests more deeply than an item's query may be
/// keyed by is evaluated in place, without exhausting the stack (#622).
#[test]
fn top_level_items_that_read_the_variant_or_nest_deeply_are_evaluated_as_before() {
    let logged = Logged::new(VARIANTS, &[("main.fol", "= For the #variant\n\nText.\n")]);
    assert!(logged.text(Some("exam")).contains("the exam"));
    assert!(logged.text(Some("markscheme")).contains("the markscheme"));

    let deep = format!("= Deep {}x{}\n", "#[".repeat(70), "]".repeat(70));
    let height = folio_syntax::parse(&deep)
        .children()
        .next()
        .map(|h| h.height());
    assert!(height.is_some_and(|h| h > 128), "{height:?}");
    assert!(text(&deep).contains('x'));
}
