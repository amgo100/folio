//! The maths extension point (SPEC §3.2, §8.4, #1583): maths functions a
//! component declares, checked when it registers and by the conformance
//! suite's maths check.

use std::sync::Arc;
use std::sync::atomic::{AtomicUsize, Ordering};

use ecow::EcoVec;
use folio_component::conformance::{Check, check_maths};
use folio_component::{
    Component, ComponentManifest, ComponentName, Declarations, MathArg, MathArgs, MathError,
    MathFunctionDecl, MathNode, MathOutput, MathParamDecl, MathParamKind, MathSpace, Name,
    Registry, SpeechPiece, Target,
};

fn name(text: &str) -> Name {
    Name::new(text).unwrap()
}

/// How a test component answers.
#[derive(Clone, Copy, PartialEq)]
enum Fault {
    None,
    Panics,
    Varies,
    BadNode,
    ForeignParam,
    Silent,
    AnswersUndeclared,
}

/// A component with one maths function, `qty(value, unit, digits:)`,
/// answering as a quantity, or with a fault.
struct Units {
    declarations: Declarations,
    fault: Fault,
    calls: AtomicUsize,
}

impl Units {
    fn new(fault: Fault) -> Self {
        Self::declaring(declarations(), fault)
    }

    fn declaring(declarations: Declarations, fault: Fault) -> Self {
        Self {
            declarations,
            fault,
            calls: AtomicUsize::new(0),
        }
    }
}

fn qty() -> MathFunctionDecl {
    MathFunctionDecl::new(name("qty"))
        .with_param(MathParamDecl::positional(
            name("value"),
            MathParamKind::Number,
        ))
        .with_param(MathParamDecl::positional(name("unit"), MathParamKind::Text))
        .with_param(MathParamDecl::named(name("digits"), MathParamKind::Value))
}

fn declarations() -> Declarations {
    let mut d = Declarations::new();
    d.math_functions = EcoVec::from([
        qty(),
        MathFunctionDecl::new(name("ce")).with_param(MathParamDecl::positional(
            name("species"),
            MathParamKind::Math,
        )),
    ]);
    d
}

impl Component for Units {
    fn manifest(&self) -> ComponentManifest {
        ComponentManifest::new(
            ComponentName::new("units").unwrap(),
            semver::Version::new(0, 0, 0),
            [Target::Pdf],
        )
    }

    fn declarations(&self) -> Declarations {
        self.declarations.clone()
    }

    fn math(&self, function: &str, args: &MathArgs) -> Option<Result<MathOutput, MathError>> {
        let n = self.calls.fetch_add(1, Ordering::SeqCst);
        match (self.fault, function) {
            (Fault::AnswersUndeclared, _) => {
                return Some(Ok(MathOutput::new([MathNode::Ident("x".into())])));
            }
            (_, "qty" | "ce") => {}
            _ => return None,
        }
        match self.fault {
            Fault::Panics => panic!("a broken function"),
            Fault::Silent => return None,
            Fault::Varies => {
                return Some(Ok(MathOutput::new([MathNode::Number(
                    n.to_string().into(),
                )])));
            }
            Fault::BadNode => return Some(Ok(MathOutput::new([MathNode::Arg(name("unit"))]))),
            Fault::ForeignParam => return Some(Err(MathError::new("no").at(name("colour")))),
            _ => {}
        }
        if function == "ce" {
            return Some(Ok(MathOutput::new([MathNode::Arg(name("species"))])
                .with_speech([SpeechPiece::Arg(name("species"))])));
        }
        let Some(MathArg::Number(value)) = args.get("value") else {
            return Some(Err(MathError::new("no value").at(name("value"))));
        };
        let unit = args.text("unit").unwrap_or_default();
        if unit.is_empty() {
            return Some(Err(
                MathError::new("a quantity needs a unit").at(name("unit"))
            ));
        }
        let digits = value.trim_start_matches('-');
        let digits = digits.split(['e', 'E']).next().unwrap_or(digits);
        Some(Ok(MathOutput::new([
            MathNode::Number(digits.into()),
            MathNode::Space(MathSpace::Thin),
            MathNode::Text(unit.into()),
        ])
        .with_speech([
            SpeechPiece::Number(value.clone()),
            SpeechPiece::words(unit),
        ])))
    }
}

#[test]
fn a_well_made_function_passes_the_check() {
    let call = MathArgs::new()
        .with(name("value"), MathArg::Number("9.81".into()))
        .with(name("unit"), MathArg::Text("m s^-2".into()));
    let report = check_maths(
        || Arc::new(Units::new(Fault::None)),
        &[("qty".into(), call)],
    );
    report.assert_passed();
}

#[test]
fn faulty_functions_fail_the_check() {
    for (fault, said) in [
        (Fault::Panics, "panicked"),
        (Fault::Varies, "differently"),
        (Fault::BadNode, "not a maths parameter"),
        (Fault::ForeignParam, "not its parameter"),
        (Fault::Silent, "answers nothing"),
        (Fault::AnswersUndeclared, "does not declare"),
    ] {
        let report = check_maths(move || Arc::new(Units::new(fault)), &[]);
        assert!(
            report
                .failures
                .iter()
                .any(|f| f.check == Check::Maths && f.message.contains(said)),
            "{said}: {:?}",
            report.failures
        );
    }
    // A call of a function the component does not declare.
    let report = check_maths(
        || Arc::new(Units::new(Fault::None)),
        &[("nope".into(), MathArgs::new())],
    );
    assert!(!report.failures.is_empty());
}

fn errors(declarations: Declarations) -> Vec<String> {
    match Registry::new().register(Units::declaring(declarations, Fault::None)) {
        Ok(()) => Vec::new(),
        Err(errors) => errors.iter().map(|e| e.to_string()).collect(),
    }
}

#[test]
fn declarations_are_checked_when_the_component_registers() {
    assert_eq!(errors(declarations()), Vec::<String>::new());
    let mut twice = declarations();
    twice.math_functions.push(qty());
    let mut named_first = Declarations::new();
    named_first.math_functions = EcoVec::from([MathFunctionDecl::new(name("f"))
        .with_param(MathParamDecl::named(name("a"), MathParamKind::Value))
        .with_param(MathParamDecl::positional(name("b"), MathParamKind::Math))]);
    let mut optional_first = Declarations::new();
    optional_first.math_functions = EcoVec::from([MathFunctionDecl::new(name("f"))
        .with_param(MathParamDecl::positional(name("a"), MathParamKind::Math).optional())
        .with_param(MathParamDecl::positional(name("b"), MathParamKind::Math))]);
    let mut same_param = Declarations::new();
    same_param.math_functions = EcoVec::from([MathFunctionDecl::new(name("f"))
        .with_param(MathParamDecl::positional(name("a"), MathParamKind::Math))
        .with_param(MathParamDecl::named(name("a"), MathParamKind::Value))]);
    for (declarations, said) in [
        (twice, "maths function `qty` is declared twice"),
        (named_first, "after a named one"),
        (optional_first, "after one a call may leave out"),
        (same_param, "declares the parameter `a` twice"),
    ] {
        let errors = errors(declarations);
        assert!(
            errors.iter().any(|e| e.contains(said)),
            "{said}: {errors:?}"
        );
    }
}
