//! The maths check of the conformance suite ([`Check::Maths`]): each maths
//! function a component declares (SPEC §3.2, §8.4) is called with the
//! calls a test gives and with arguments made from its parameters' kinds,
//! on two copies of the component and twice on one. It must answer each
//! call, alike each time and without a panic, with nodes the core can hold
//! or an error about a parameter it has; and it must answer nothing for a
//! name it does not declare.

use std::panic::{AssertUnwindSafe, catch_unwind};
use std::sync::Arc;

use ecow::{EcoString, eco_format};

use super::{Check, Report};
use crate::component::Component;
use crate::math::{
    MathArg, MathArgs, MathError, MathFunctionDecl, MathOutput, MathParamKind, check_output,
};
use crate::value::Value;

/// A name no component declares as a maths function.
const UNDECLARED: &str = "conformance-undeclared";

/// What a call answered, or that it panicked.
type Answer = Result<Option<Result<MathOutput, MathError>>, ()>;

/// Runs the check on the components `make` makes, with the calls a test
/// gave by function name.
pub(super) fn check(
    make: &dyn Fn() -> Arc<dyn Component>,
    calls: &[(EcoString, MathArgs)],
    report: &mut Report,
) {
    let (a, b) = (make(), make());
    let declarations = a.declarations();
    for (function, _) in calls {
        if !declarations
            .math_functions
            .iter()
            .any(|f| f.name.as_str() == function.as_str())
        {
            report.fail(
                Check::Maths,
                None,
                eco_format!("the suite calls `{function}`, which the component does not declare"),
            );
        }
    }
    for decl in &declarations.math_functions {
        let mut all: Vec<MathArgs> = calls
            .iter()
            .filter(|(f, _)| f.as_str() == decl.name.as_str())
            .map(|(_, args)| args.clone())
            .collect();
        all.extend(generated(decl));
        for args in &all {
            let answers = [
                call(&*a, decl, args),
                call(&*a, decl, args),
                call(&*b, decl, args),
            ];
            let said = describe(args);
            let first = match &answers[0] {
                Err(()) => {
                    report.fail(
                        Check::Maths,
                        None,
                        eco_format!("`{}` panicked on {said}", decl.name),
                    );
                    continue;
                }
                Ok(answer) => answer,
            };
            if answers.iter().any(|other| other.as_ref() != Ok(first)) {
                report.fail(
                    Check::Maths,
                    None,
                    eco_format!(
                        "`{}` answers {said} differently between calls or copies of the component",
                        decl.name
                    ),
                );
            }
            match first {
                None => report.fail(
                    Check::Maths,
                    None,
                    eco_format!("`{}` is declared but answers nothing for {said}", decl.name),
                ),
                Some(Ok(output)) => {
                    for problem in check_output(decl, output) {
                        report.fail(
                            Check::Maths,
                            None,
                            eco_format!("`{}` answers {said} with {problem}", decl.name),
                        );
                    }
                }
                Some(Err(error)) => {
                    if let Some(param) = &error.param
                        && decl.param(param.as_str()).is_none()
                    {
                        report.fail(
                            Check::Maths,
                            None,
                            eco_format!(
                                "`{}` answers {said} with an error about `{param}`, which is \
                                 not its parameter",
                                decl.name
                            ),
                        );
                    }
                    if error.message.is_empty() {
                        report.fail(
                            Check::Maths,
                            None,
                            eco_format!(
                                "`{}` answers {said} with an error that says nothing",
                                decl.name
                            ),
                        );
                    }
                }
            }
        }
    }
    let undeclared = catch_unwind(AssertUnwindSafe(|| {
        a.math(UNDECLARED, &MathArgs::new()).is_none()
    }));
    if !matches!(undeclared, Ok(true)) {
        report.fail(
            Check::Maths,
            None,
            "the component answers a maths function it does not declare",
        );
    }
}

fn call(component: &dyn Component, decl: &MathFunctionDecl, args: &MathArgs) -> Answer {
    catch_unwind(AssertUnwindSafe(|| {
        component.math(decl.name.as_str(), args)
    }))
    .map_err(|_| ())
}

/// Calls made from the parameters' kinds: the required parameters alone,
/// and every parameter, each with each of its kind's samples in turn.
fn generated(decl: &MathFunctionDecl) -> Vec<MathArgs> {
    let mut out = Vec::new();
    for every in [false, true] {
        let params: Vec<_> = decl.params.iter().filter(|p| every || p.required).collect();
        let most = params
            .iter()
            .map(|p| samples(p.kind).len())
            .max()
            .unwrap_or(1);
        for k in 0..most {
            let mut args = MathArgs::new();
            for param in &params {
                let samples = samples(param.kind);
                args = args.with(param.name.clone(), samples[k % samples.len()].clone());
            }
            if !out.contains(&args) {
                out.push(args);
            }
        }
    }
    out
}

/// What a parameter of a kind is called with.
fn samples(kind: MathParamKind) -> Vec<MathArg> {
    match kind {
        MathParamKind::Math => vec![MathArg::Math],
        MathParamKind::Number => ["9.81", "-6.02e23", "0", "12345.678"]
            .into_iter()
            .map(|n| MathArg::Number(n.into()))
            .collect(),
        MathParamKind::Text => ["m", "", "kg m s^-2"]
            .into_iter()
            .map(|t| MathArg::Text(t.into()))
            .collect(),
        MathParamKind::Value => vec![
            MathArg::Value(Value::Int(3)),
            MathArg::Value(Value::Bool(true)),
            MathArg::Value(Value::Str("both".into())),
            MathArg::Value(Value::None),
        ],
    }
}

/// A call's arguments, for a failure's message.
fn describe(args: &MathArgs) -> EcoString {
    if args.args.is_empty() {
        return "a call without arguments".into();
    }
    let mut out = EcoString::from("(");
    for (i, (name, arg)) in args.args.iter().enumerate() {
        if i > 0 {
            out.push_str(", ");
        }
        let value = match arg {
            MathArg::Math => EcoString::from("[maths]"),
            MathArg::Number(n) => n.clone(),
            MathArg::Text(t) => eco_format!("{t:?}"),
            MathArg::Value(v) => eco_format!("{v:?}"),
        };
        out.push_str(&eco_format!("{name}: {value}"));
    }
    out.push(')');
    out
}
