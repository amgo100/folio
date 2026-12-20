//! Components' maths functions (SPEC §3.2, §8.4, #1583): a component
//! declares functions that a formula calls, answering ordinary nodes of the
//! maths tree with what speech says for them. Layout, the OMML writer, the
//! reading and the page mirror's speech treat a call as its nodes, so a
//! function can set a quantity exactly as the core's own `qty` does.

use std::io::{Cursor, Read};

use ecow::{EcoString, EcoVec};
use folio::eval::{Content, Node, Value};
use folio::mirror::formula_speech;
use folio::{BuildKey, Severity, Target, World, diag};
use folio_component::{
    Component, ComponentManifest, ComponentName, Declarations, MathAlphabet, MathArgs, MathError,
    MathFunctionDecl, MathNode, MathOutput, MathParamDecl, MathParamKind, MathSpace, Name,
    SpeechPiece,
};
use folio_math::{NumberFormat, Row};

const MINUS: &str = "\u{2212}";

fn name(text: &str) -> Name {
    Name::new(text).unwrap()
}

/// A component of science notation: `qty` as the core sets a quantity,
/// `ce` for a chemical species, and two functions that answer badly.
struct Sci;

impl Sci {
    /// The nodes of a number literal: a minus sign, the mantissa, and a
    /// power of ten, as `folio_math::Quantity::lower` sets them.
    fn number(literal: &str, out: &mut Vec<MathNode>) {
        let (negative, rest) = match literal.strip_prefix('-') {
            Some(rest) => (true, rest),
            None => (false, literal),
        };
        if negative {
            out.push(MathNode::symbol(MINUS));
        }
        let (mantissa, exponent) = match rest.split_once(['e', 'E']) {
            Some((m, e)) => (m, Some(e)),
            None => (rest, None),
        };
        out.push(MathNode::Number(mantissa.into()));
        if let Some(exponent) = exponent {
            let exponent: i32 = exponent.parse().unwrap();
            out.push(MathNode::symbol("×"));
            out.push(MathNode::Attach {
                base: EcoVec::from([MathNode::Number("10".into())]),
                sub: None,
                sup: Some(Self::signed(exponent)),
                pre_sub: None,
                pre_sup: None,
            });
        }
    }

    fn signed(n: i32) -> EcoVec<MathNode> {
        let mut out = EcoVec::new();
        if n < 0 {
            out.push(MathNode::symbol(MINUS));
        }
        out.push(MathNode::Number(n.unsigned_abs().to_string().into()));
        out
    }

    /// The nodes of a unit, `m s^-2`: each factor upright, with its power,
    /// a thin space between factors.
    fn unit(text: &str, out: &mut Vec<MathNode>) -> Result<(), MathError> {
        for (i, factor) in text.split_whitespace().enumerate() {
            if i > 0 {
                out.push(MathNode::Space(MathSpace::Thin));
            }
            let (symbol, power) = match factor.split_once('^') {
                Some((s, p)) => (
                    s,
                    p.parse::<i32>().map_err(|_| {
                        MathError::new(format!("`{p}` is not a power"))
                            .at(name("unit"))
                            .with_hint("write a whole number, as in `s^-2`")
                    })?,
                ),
                None => (factor, 1),
            };
            let symbol = MathNode::symbol_of(symbol, folio_component::SymbolClass::Normal);
            if power == 1 {
                out.push(symbol);
            } else {
                out.push(MathNode::Attach {
                    base: EcoVec::from([symbol]),
                    sub: None,
                    sup: Some(Self::signed(power)),
                    pre_sub: None,
                    pre_sup: None,
                });
            }
        }
        Ok(())
    }
}

impl Component for Sci {
    fn manifest(&self) -> ComponentManifest {
        ComponentManifest::new(
            ComponentName::new("sci").unwrap(),
            semver::Version::new(0, 0, 0),
            [Target::Pdf, Target::Docx, Target::Pptx],
        )
    }

    fn declarations(&self) -> Declarations {
        let mut out = Declarations::new();
        out.math_functions = EcoVec::from([
            MathFunctionDecl::new(name("qty"))
                .with_param(MathParamDecl::positional(
                    name("value"),
                    MathParamKind::Number,
                ))
                .with_param(MathParamDecl::positional(name("unit"), MathParamKind::Text))
                .with_description("a quantity with its unit"),
            MathFunctionDecl::new(name("ce"))
                .with_param(MathParamDecl::positional(
                    name("species"),
                    MathParamKind::Math,
                ))
                .with_param(MathParamDecl::named(name("state"), MathParamKind::Text)),
            MathFunctionDecl::new(name("same"))
                .with_param(MathParamDecl::positional(name("body"), MathParamKind::Math)),
            MathFunctionDecl::new(name("bad")),
            MathFunctionDecl::new(name("silent")),
        ]);
        out
    }

    fn math(&self, function: &str, args: &MathArgs) -> Option<Result<MathOutput, MathError>> {
        match function {
            "qty" => {
                let value = args.number("value")?;
                let unit = args.text("unit")?;
                let mut nodes = Vec::new();
                Self::number(value, &mut nodes);
                nodes.push(MathNode::Space(MathSpace::Thin));
                if let Err(error) = Self::unit(unit, &mut nodes) {
                    return Some(Err(error));
                }
                let words: EcoString = match unit {
                    "m s^-2" => "metres per second squared".into(),
                    other => other.into(),
                };
                Some(Ok(MathOutput::new(nodes).with_speech([
                    SpeechPiece::Number(value.into()),
                    SpeechPiece::words_in(words, "metra na sekundę do kwadratu"),
                ])))
            }
            "ce" => {
                let mut nodes = vec![MathNode::Styled {
                    alphabet: MathAlphabet::Upright,
                    body: EcoVec::from([MathNode::Arg(name("species"))]),
                }];
                if let Some(state) = args.text("state") {
                    nodes.push(MathNode::Text(format!("({state})").into()));
                }
                Some(Ok(MathOutput::new(nodes).with_speech([
                    SpeechPiece::words_in("the species", "związek"),
                    SpeechPiece::Arg(name("species")),
                ])))
            }
            "same" => Some(Ok(MathOutput::new([MathNode::Arg(name("body"))]))),
            "bad" => Some(Ok(MathOutput::new([MathNode::Number("x1".into())]))),
            _ => None,
        }
    }
}

const MANIFEST: &str = "[project]\nentry = \"main.fol\"\nedition = \"2027\"\ncompiler = \"0.0.0\"\n\
                        lang = \"en-GB\"\nstyles = [\"main.fsty\"]\n\n\
                        [components]\nsci = { version = \"0.0.0\" }\n\n\
                        [variants.notes]\ntargets = [\"pdf\", \"docx\"]\n";

fn world(main: &str) -> World {
    let mut registry = folio::WorldBuilder::first_party();
    registry.register(Sci).unwrap();
    let mut world = World::builder()
        .components(registry)
        .build(MANIFEST, None)
        .unwrap();
    world
        .set_source(
            "main.fsty",
            "doc { font: \"Source Serif 4\"; font-size: 10pt; }\n.pl { lang: \"pl\"; }\n",
        )
        .unwrap();
    world.set_source("main.fol", main).unwrap();
    world
}

fn notes(target: Target) -> BuildKey {
    BuildKey {
        variant: Some(name("notes")),
        version: None,
        target,
    }
}

/// The errors of the PDF build, each with the text its span points at.
fn errors(world: &World) -> Vec<(String, String)> {
    let compiled = folio::compile(world, Target::Pdf, Some(&name("notes"))).unwrap();
    let main = world.source("main.fol").unwrap();
    compiled
        .diagnostics
        .iter()
        .filter(|d| d.severity == Severity::Error)
        .map(|d| {
            let at = diag::locate(world, d.span)
                .map(|location| main.text()[location.bytes].to_string())
                .unwrap_or_default();
            (d.message.to_string(), at)
        })
        .collect()
}

/// The first line's row of each formula in `main`, in order.
fn rows(world: &World) -> Vec<Row> {
    fn walk(content: &Content, out: &mut Vec<Row>) {
        for node in content.nodes() {
            let Node::Element(element) = node else {
                continue;
            };
            if element.name.to_string() == "math"
                && let Some(Value::Math(formula)) = element.field("tree")
            {
                out.push(formula.lines()[0].row.clone());
            }
            for (_, value) in element.fields.iter() {
                if let Value::Content(inner) = value {
                    walk(inner, out);
                }
            }
        }
    }
    let content = folio::evaluate(world, None).unwrap().unwrap();
    let mut out = Vec::new();
    walk(&content, &mut out);
    out
}

/// The call's body in the row, and the quantity's nodes in the other.
fn call_body(row: &Row) -> Row {
    match row.nodes() {
        [folio_math::Node::Call(call)] => call.body.clone(),
        other => panic!("not one call: {other:?}"),
    }
}

fn lowered(row: &Row) -> Row {
    match row.nodes() {
        [folio_math::Node::Quantity(quantity)] => quantity.lower(&NumberFormat::POINT),
        other => panic!("not one quantity: {other:?}"),
    }
}

#[test]
fn a_maths_function_can_set_a_quantity_as_the_core_does() {
    for (value, unit) in [
        ("9.81", "m s^-2"),
        ("-6.02e23", "mol^-1"),
        ("0.5", "kg"),
        ("3.00e8", "m s^-1"),
    ] {
        let world = world(&format!(
            "$sci.qty({value}, \"{unit}\")$ and $qty({value}, \"{unit}\")$.\n"
        ));
        assert_eq!(errors(&world), Vec::new());
        let rows = rows(&world);
        assert_eq!(rows.len(), 2);
        assert_eq!(
            call_body(&rows[0]).repr(),
            lowered(&rows[1]).repr(),
            "{value} {unit}"
        );
    }
}

/// The `m:oMath` elements of a DOCX build, in order.
fn office_maths(world: &World) -> Vec<String> {
    let compiled = folio::compile(world, Target::Docx, Some(&name("notes"))).unwrap();
    let bytes = compiled.output.expect("a DOCX build writes a file");
    let mut archive = zip::ZipArchive::new(Cursor::new(bytes.to_vec())).unwrap();
    let mut document = String::new();
    archive
        .by_name("word/document.xml")
        .unwrap()
        .read_to_string(&mut document)
        .unwrap();
    document
        .split("<m:oMath")
        .skip(1)
        .filter(|piece| !piece.starts_with("Para"))
        .map(|piece| piece[..piece.find("</m:oMath>").unwrap()].to_string())
        .collect()
}

#[test]
fn a_calls_numbers_are_written_in_the_format_of_its_text() {
    let world = world(
        "#section(class: \"pl\")[$a = sci.qty(12345.6, \"m s^-2\")$ i $a = qty(12345.6, \"m s^-2\")$.]\n",
    );
    assert_eq!(errors(&world), Vec::new());
    let maths = office_maths(&world);
    assert_eq!(maths.len(), 2, "{maths:?}");
    assert_eq!(maths[0], maths[1]);
    let grouped = format!("12{}345,6", folio_math::quantity::GROUP_SEPARATOR);
    assert!(maths[0].contains(&grouped), "{}", maths[0]);
}

#[test]
fn a_calls_speech_is_what_the_function_says() {
    let text = "Here $a = sci.qty(9.81, \"m s^-2\")$ and $ce(H_2 O, state: \"l\")$.\n\n\
                #section(class: \"pl\")[Tu $a = sci.qty(9.81, \"m s^-2\")$.]\n";
    let world = world(text);
    assert_eq!(errors(&world), Vec::new());
    let key = notes(Target::Pdf);
    let at = text.find("sci.qty").unwrap();
    let said = formula_speech(&world, &key, "main.fol", at)
        .unwrap()
        .unwrap();
    assert_eq!(said, "a equals 9.81 metres per second squared");
    let at = text.find("ce(").unwrap();
    let said = formula_speech(&world, &key, "main.fol", at)
        .unwrap()
        .unwrap();
    assert!(said.starts_with("the species H"), "{said}");
    let at = text.rfind("sci.qty").unwrap();
    let said = formula_speech(&world, &key, "main.fol", at)
        .unwrap()
        .unwrap();
    assert_eq!(said, "a równa się 9,81 metra na sekundę do kwadratu");
}

#[test]
fn a_maths_argument_keeps_its_own_row_and_span() {
    let text = "$ce(H_2 O, state: \"aq\")$\n";
    let world = world(text);
    assert_eq!(errors(&world), Vec::new());
    let rows = rows(&world);
    let [folio_math::Node::Call(call)] = rows[0].nodes() else {
        panic!("{}", rows[0].repr());
    };
    assert_eq!(call.function, "sci.ce");
    let species = call.arg("species").expect("the species is placed");
    let source = world.source("main.fol").unwrap();
    let at = diag::locate(&world, species.span.into()).unwrap();
    assert_eq!(&source.text()[at.bytes], "H_2 O");
    // Written in Word as its nodes: the species upright, then the state.
    let maths = office_maths(&world);
    assert!(maths[0].contains(">H</m:t>"), "{}", maths[0]);
    assert!(maths[0].contains("(aq)"), "{}", maths[0]);
    // And laid out without a word.
    let compiled = folio::compile(&world, Target::Pdf, Some(&name("notes"))).unwrap();
    assert!(compiled.output.is_some());
}

#[test]
fn a_calls_mistakes_are_errors_at_what_is_wrong() {
    let cases: &[(&str, (&str, &str))] = &[
        (
            "$sci.qty(9.81)$",
            ("`sci.qty` needs its argument `unit`", "sci.qty(9.81)"),
        ),
        (
            "$sci.qty(9.81, \"m\", digits: 3)$",
            ("`sci.qty` has no argument `digits`", "digits: 3"),
        ),
        (
            "$sci.qty(9.81, \"m\", \"s\")$",
            ("`sci.qty` takes 2 positional arguments", "\"s\""),
        ),
        (
            "$sci.qty(9.81, x)$",
            ("`unit` of `sci.qty` takes text", "x"),
        ),
        (
            "$sci.qty(9.81, \"s^two\")$",
            ("`two` is not a power", "\"s^two\""),
        ),
        (
            "$sci.bad()$",
            (
                "the `sci` component answered `sci.bad` with what a formula cannot hold: \
                 `x1` is not a number literal",
                "sci.bad()",
            ),
        ),
        (
            "$sci.silent()$",
            (
                "the `sci` component declares `sci.silent` but did not answer its call",
                "sci.silent()",
            ),
        ),
        ("$sci.nope(1)$", ("unknown symbol `sci.nope`", "sci.nope")),
    ];
    for (main, (message, at)) in cases {
        let world = world(&format!("{main}\n"));
        let errors = errors(&world);
        assert!(
            errors
                .iter()
                .any(|(m, a)| m.starts_with(message) && a == at),
            "{main}: {errors:?}"
        );
    }
}

#[test]
fn the_cores_own_names_come_first() {
    // `qty` is the core's; `ce` is the one component's that declares it.
    let world = world("$qty(1, \"m\")$ $ce(O_2)$\n");
    assert_eq!(errors(&world), Vec::new());
    let rows = rows(&world);
    assert!(matches!(rows[0].nodes(), [folio_math::Node::Quantity(_)]));
    assert!(matches!(rows[1].nodes(), [folio_math::Node::Call(_)]));
}

#[test]
fn a_call_is_set_as_the_nodes_it_answers() {
    // An arrow the call answers takes its limits as the arrow written in
    // its place does, and an operator its operand.
    let world = world(
        "$sci.same(->)^\"heat\"$ $->^\"heat\"$ $sci.same(sin) x$ $sin x$ \
         $a sci.same(+) b$ $a + b$\n",
    );
    assert_eq!(errors(&world), Vec::new());
    let maths = office_maths(&world);
    assert_eq!(maths.len(), 6, "{maths:?}");
    assert!(maths[0].contains("<m:limUpp>"), "{}", maths[0]);
    for pair in maths.chunks(2) {
        assert_eq!(pair[0], pair[1]);
    }
}
