//! The units component's maths functions, called as the core calls them:
//! their plain text and what speech says (SPEC §8.1, §13.7).

use ecow::EcoString;
use folio_component::{Component, MathArg, MathArgs, Name, SpeechPiece, TextPiece};
use folio_component_units::Units;

fn name(text: &str) -> Name {
    Name::new(text).unwrap()
}

fn qty(value: &str, unit: &str, pm: Option<&str>) -> MathArgs {
    let mut args = MathArgs::new()
        .with(name("value"), MathArg::Number(value.into()))
        .with(name("unit"), MathArg::Text(unit.into()));
    if let Some(pm) = pm {
        args = args.with(name("pm"), MathArg::Number(pm.into()));
    }
    args
}

/// The plain text of a call, its powers as `^`.
fn plain(function: &str, args: &MathArgs) -> String {
    let output = Units::new().math(function, args).unwrap().unwrap();
    let mut text = String::new();
    for piece in output.plain.expect("a quantity has plain text") {
        match piece {
            TextPiece::Text(t) | TextPiece::Number(t) => text.push_str(&t),
            TextPiece::Raised(t) => {
                text.push('^');
                text.push_str(&t);
            }
            _ => unreachable!(),
        }
    }
    text
}

/// What speech says for a call, in English or Polish.
fn said(args: &MathArgs, polish: bool) -> String {
    let output = Units::new().math("qty", args).unwrap().unwrap();
    let mut words: Vec<EcoString> = Vec::new();
    for piece in output.speech.expect("a quantity is said") {
        match piece {
            SpeechPiece::Words {
                english,
                polish: pl,
            } => words.push(if polish {
                pl.unwrap_or(english)
            } else {
                english
            }),
            SpeechPiece::Number(n) => words.push(n),
            _ => unreachable!(),
        }
    }
    words.join(" ")
}

#[test]
fn quantities_as_plain_text() {
    assert_eq!(plain("qty", &qty("12", "m", None)), "12\u{202f}m");
    assert_eq!(
        plain("qty", &qty("9.81", "m s^-2", None)),
        "9.81\u{202f}m\u{202f}s^−2"
    );
    assert_eq!(plain("qty", &qty("45", "deg", None)), "45°");
    assert_eq!(
        plain("qty", &qty("9.81", "m s^-2", Some("0.02"))),
        "(9.81\u{a0}±\u{a0}0.02)\u{202f}m\u{202f}s^−2"
    );
    assert_eq!(
        plain("qty", &qty("-6.02e23", "mol^-1", None)),
        "−6.02×10^23\u{202f}mol^−1"
    );
    let unit = MathArgs::new().with(name("unit"), MathArg::Text("kg".into()));
    assert_eq!(plain("unit", &unit), "kg");
}

#[test]
fn quantities_say_their_units() {
    let en = |v: &str, u: &str| said(&qty(v, u, None), false);
    assert_eq!(en("9.81", "m s^-2"), "9.81 metres per second squared");
    assert_eq!(en("1", "kg"), "1 kilogram");
    assert_eq!(en("85", "kg"), "85 kilograms");
    assert_eq!(en("12", "kohm"), "12 kiloohms");
    let pl = |v: &str, u: &str| said(&qty(v, u, None), true);
    assert_eq!(pl("9.81", "m s^-2"), "9.81 metra na sekundę do kwadratu");
    assert_eq!(pl("25", "m^3"), "25 metrów do sześcianu");
    assert_eq!(pl("3", "N"), "3 niutony");
    assert_eq!(pl("25", "J"), "25 dżuli");
}

#[test]
fn units_it_does_not_know_are_errors() {
    let error = Units::new()
        .math("qty", &qty("1", "m/s", None))
        .unwrap()
        .unwrap_err();
    assert!(error.message.contains('/'), "{}", error.message);
    assert!(Units::new().math("num", &MathArgs::new()).is_none());
}
