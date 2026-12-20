//! Decimal numbers as they are written or rounded (SPEC §8.1).

use folio_component::Decimal;

#[test]
fn rounding_to_a_decimal_place() {
    let round = |n: &str, place: i64| Decimal::parse(n).unwrap().round_to_place(place).to_string();
    assert_eq!(round("12.3456", -3), "12.346");
    assert_eq!(round("1.5", -1), "1.5");
    assert_eq!(round("0.2", -3), "0.200");
    assert_eq!(round("1234", 2), "1200");
    assert_eq!(round("999", 1), "1000");
    assert_eq!(round("3.004e8", 6), "3.00e8");
    assert_eq!(round("9.996e3", 1), "1.000e4");
    assert_eq!(round("99e3", 4), "10e4");
    assert_eq!(round("0.4", 0), "0");
    assert_eq!(round("0.6", 0), "1");
    assert_eq!(round("-0.04", -1), "0.0");
    assert_eq!(round("-1.25", -1), "-1.3");
    assert_eq!(round("12", 5), "0");
    // Zero needs no power of ten, only the decimals that reach the place.
    assert_eq!(round("1.5e3", 4), "0");
    assert_eq!(round("1.5e-3", -2), "0.00");
    // However far the place, the number keeps within its digits.
    assert!(round("1", -1_000_000).len() <= folio_component::MAX_DIGITS + 1);
    assert_eq!(round("5", 1_000_000), "0");
}

#[test]
fn places_of_significant_figures() {
    let place = |n: &str, figure: u32| Decimal::parse(n).unwrap().figure_place(figure);
    assert_eq!(place("9.81", 3), -2);
    assert_eq!(place("60", 1), 1);
    assert_eq!(place("2.6e5", 2), 4);
    assert_eq!(place("0.020", 2), -3);
    assert_eq!(place("0.00", 3), -2);
}

