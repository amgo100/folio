//! Fits (SPEC §13.3): a model fitted to a data series by least squares,
//! its curve, and its equation as a formula in the axes' quantities.
//!
//! The arithmetic is plain and in a fixed order, so the same data give the
//! same coefficients on every platform (SPEC §2.4).

/// A model a fit can take: `model: "linear"` and so on (D-1137-1).
#[derive(Debug, Copy, Clone, PartialEq, Eq)]
pub(crate) enum Model {
    /// `y = a x + b`.
    Linear,
    /// `y = k x`, through the origin.
    Proportional,
    /// `y = a x² + b x + c`.
    Quadratic,
    /// `y = A e^(k x)`, fitted as a line to `ln y` (log-linear).
    Exponential,
}

impl Model {
    /// The model a field names; `None` for another name.
    pub(crate) fn from_name(name: &str) -> Option<Self> {
        Some(match name {
            "linear" => Self::Linear,
            "proportional" => Self::Proportional,
            "quadratic" => Self::Quadratic,
            "exponential" => Self::Exponential,
            _ => return None,
        })
    }

    /// The names of the models, as a field takes them.
    pub(crate) const NAMES: [&'static str; 4] =
        ["linear", "proportional", "quadratic", "exponential"];

    /// How many distinct x values a fit of the model needs.
    pub(crate) fn needs(self) -> usize {
        match self {
            Self::Proportional => 1,
            Self::Linear | Self::Exponential => 2,
            Self::Quadratic => 3,
        }
    }
}

/// A fitted model: the coefficients of its polynomial, the constant first
/// (`c`, `b`, `a` for `a x² + b x + c`); for an exponential, `A` and `k`.
#[derive(Debug, Clone, PartialEq)]
pub(crate) struct Fitted {
    pub model: Model,
    pub coefficients: Vec<f64>,
}

impl Fitted {
    /// The model's value at `x`.
    pub(crate) fn at(&self, x: f64) -> f64 {
        match (self.model, self.coefficients.as_slice()) {
            (Model::Exponential, [a, k]) => a * libm::exp(k * x),
            // Horner's rule, from the highest power.
            _ => self
                .coefficients
                .iter()
                .rev()
                .fold(0.0, |acc, c| acc * x + c),
        }
    }
}

/// The least-squares fit of `model` to `points`; `None` where the points do
/// not determine it (too few distinct x values, or values too large). An
/// exponential is fitted as a line to the logarithms of the values, so its
/// points must all lie above zero.
pub(crate) fn fit(model: Model, points: &[(f64, f64)]) -> Option<Fitted> {
    if model == Model::Exponential {
        if points.iter().any(|p| p.1 <= 0.0) {
            return None;
        }
        let logs: Vec<(f64, f64)> = points.iter().map(|&(x, y)| (x, libm::log(y))).collect();
        let line = fit(Model::Linear, &logs)?;
        let a = libm::exp(line.coefficients[0]);
        let k = line.coefficients[1];
        return (a.is_finite() && k.is_finite()).then(|| Fitted {
            model,
            coefficients: vec![a, k],
        });
    }
    let mut xs: Vec<f64> = points.iter().map(|p| p.0).collect();
    xs.sort_by(f64::total_cmp);
    xs.dedup();
    if xs.len() < model.needs() || (model == Model::Proportional && xs == [0.0]) {
        return None;
    }
    let n = points.len() as f64;
    let coefficients = match model {
        Model::Proportional => {
            let sxy: f64 = points.iter().map(|(x, y)| x * y).sum();
            let sxx: f64 = points.iter().map(|(x, _)| x * x).sum();
            vec![0.0, sxy / sxx]
        }
        Model::Linear => {
            // About the means, for precision.
            let xm = points.iter().map(|p| p.0).sum::<f64>() / n;
            let ym = points.iter().map(|p| p.1).sum::<f64>() / n;
            let sxx: f64 = points.iter().map(|(x, _)| (x - xm) * (x - xm)).sum();
            let sxy: f64 = points.iter().map(|(x, y)| (x - xm) * (y - ym)).sum();
            let a = sxy / sxx;
            vec![ym - a * xm, a]
        }
        Model::Quadratic => {
            // In u = (x - mean) / spread, so that the equations stay well
            // scaled whatever the x values' size, then back in x.
            let xm = points.iter().map(|p| p.0).sum::<f64>() / n;
            let spread = points
                .iter()
                .map(|p| (p.0 - xm).abs())
                .fold(0.0_f64, f64::max);
            let mut s = [0.0_f64; 5];
            let mut t = [0.0_f64; 3];
            for &(x, y) in points {
                let u = (x - xm) / spread;
                let mut power = 1.0;
                for (k, sk) in s.iter_mut().enumerate() {
                    *sk += power;
                    if k < 3 {
                        t[k] += power * y;
                    }
                    power *= u;
                }
            }
            // [s4 s3 s2; s3 s2 s1; s2 s1 s0] [p q r] = [t2 t1 t0].
            let m = [
                [s[4], s[3], s[2], t[2]],
                [s[3], s[2], s[1], t[1]],
                [s[2], s[1], s[0], t[0]],
            ];
            let [p, q, r] = solve3(m)?;
            // y = p u² + q u + r with u = (x - xm) / spread.
            let (p, q) = (p / (spread * spread), q / spread);
            vec![p * xm * xm - q * xm + r, q - 2.0 * p * xm, p]
        }
        Model::Exponential => unreachable!("fitted above"),
    };
    coefficients
        .iter()
        .all(|c| c.is_finite())
        .then_some(Fitted {
            model,
            coefficients,
        })
}

/// The solution of three linear equations, each row its coefficients and
/// then its right-hand side, by elimination with partial pivoting; `None`
/// where they have no single solution.
fn solve3(mut m: [[f64; 4]; 3]) -> Option<[f64; 3]> {
    let scale = m
        .iter()
        .flat_map(|row| row[..3].iter())
        .fold(0.0_f64, |a, v| a.max(v.abs()));
    if scale == 0.0 || !scale.is_finite() {
        return None;
    }
    for col in 0..3 {
        let pivot = (col..3)
            .max_by(|&a, &b| m[a][col].abs().total_cmp(&m[b][col].abs()).then(b.cmp(&a)))
            .expect("a row");
        if m[pivot][col].abs() <= scale * 1e-12 {
            return None;
        }
        m.swap(col, pivot);
        let top = m[col];
        for row in m.iter_mut().skip(col + 1) {
            let f = row[col] / top[col];
            for (cell, above) in row.iter_mut().zip(top).skip(col) {
                *cell -= f * above;
            }
        }
    }
    let mut x = [0.0; 3];
    for row in (0..3).rev() {
        let rest: f64 = (row + 1..3).map(|k| m[row][k] * x[k]).sum();
        x[row] = (m[row][3] - rest) / m[row][row];
    }
    Some(x)
}

/// A number rounded to `digits` significant figures, as native maths
/// writes it: `4.90`, `-0.0123`, `12300`, or `1.20 times 10^(-5)` for one
/// far from 1. The maths sets it in the number format of its language.
pub(crate) fn significant(value: f64, digits: usize) -> String {
    let digits = digits.clamp(1, 15);
    if value == 0.0 || !value.is_finite() {
        return "0".into();
    }
    // The power of ten of its first digit, found without logarithms.
    let mut mantissa = value.abs();
    let mut exponent: i32 = 0;
    while mantissa >= 10.0 {
        mantissa /= 10.0;
        exponent += 1;
    }
    while mantissa < 1.0 {
        mantissa *= 10.0;
        exponent -= 1;
    }
    let sign = if value < 0.0 { "-" } else { "" };
    let decimals = digits as i32 - 1 - exponent;
    if (-4..6).contains(&exponent) {
        if decimals >= 0 {
            let text = format!("{:.*}", decimals as usize, value);
            // Rounding may carry into a new digit: 9.996 → 10.0, not 10.00.
            let mut next = 1.0;
            for _ in 0..exponent.abs() {
                next = if exponent >= 0 {
                    next * 10.0
                } else {
                    next / 10.0
                };
            }
            let next = next * 10.0;
            match text.trim_start_matches('-').parse::<f64>() {
                Ok(rounded) if rounded >= next && decimals > 0 => {
                    format!("{:.*}", decimals as usize - 1, value)
                }
                _ => text,
            }
        } else {
            // Rounded to tens, hundreds and so on.
            let mut unit = 1.0;
            for _ in 0..-decimals {
                unit *= 10.0;
            }
            format!("{sign}{:.0}", (value.abs() / unit).round() * unit)
        }
    } else {
        let mantissa = format!("{:.*}", digits - 1, mantissa);
        // Rounding may carry into a new digit: 9.996 → 10.0.
        let (mantissa, exponent) = if mantissa.starts_with("10") {
            (format!("{:.*}", digits - 1, 1.0), exponent + 1)
        } else {
            (mantissa, exponent)
        };
        format!("{sign}{mantissa} times 10^({exponent})")
    }
}

/// A quantity's symbol as native maths writes it: a single character as
/// it is, letters and digits each a variable, else as text.
pub(crate) fn symbol(quantity: &str) -> String {
    if quantity.chars().count() == 1 && quantity.chars().all(char::is_alphanumeric) {
        return quantity.into();
    }
    if quantity.chars().all(char::is_alphanumeric) {
        let chars: Vec<String> = quantity.chars().map(String::from).collect();
        return chars.join(" ");
    }
    format!("\"{}\"", quantity.replace(['"', '\\'], ""))
}

/// The equation of a fitted model in native maths, in the quantities `y`
/// and `x`, its coefficients to `digits` significant figures: `v = 4.90 t`,
/// `y = 2.00 x^2 - 3.10 x + 0.500`. A term that is less than a part in
/// `10^digits` of the largest term anywhere in `domain` is left out, as
/// the error of the arithmetic is: `y = 2.00 x`, not `y = 2.00 x - 1.11
/// times 10^(-16)`.
pub(crate) fn equation(
    fitted: &Fitted,
    y: &str,
    x: &str,
    digits: usize,
    domain: (f64, f64),
) -> String {
    let (x, y) = (symbol(x), symbol(y));
    if let (Model::Exponential, [a, k]) = (fitted.model, fitted.coefficients.as_slice()) {
        return format!(
            "{y} = {} e^({} {x})",
            significant(*a, digits),
            significant(*k, digits)
        );
    }
    let power = |k: usize| match k {
        0 => String::new(),
        1 => format!(" {x}"),
        k => format!(" {x}^{k}"),
    };
    let reach = domain.0.abs().max(domain.1.abs());
    let size = |k: usize, c: f64| {
        let mut size = c.abs();
        for _ in 0..k {
            size *= reach;
        }
        size
    };
    let largest = fitted
        .coefficients
        .iter()
        .enumerate()
        .map(|(k, &c)| size(k, c))
        .fold(0.0_f64, f64::max);
    let mut floor = largest;
    for _ in 0..digits.clamp(1, 15) {
        floor /= 10.0;
    }
    let mut out = format!("{y} =");
    let mut first = true;
    for (k, &c) in fitted.coefficients.iter().enumerate().rev() {
        let text = significant(c.abs(), digits);
        if c == 0.0 || size(k, c) < floor {
            continue;
        }
        let term = match (first, c < 0.0) {
            (true, true) => format!(" -{text}"),
            (true, false) => format!(" {text}"),
            (false, true) => format!(" - {text}"),
            (false, false) => format!(" + {text}"),
        };
        out.push_str(&term);
        out.push_str(&power(k));
        first = false;
    }
    if first {
        out.push_str(" 0");
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    fn close(a: f64, b: f64) -> bool {
        (a - b).abs() <= 1e-9 * (1.0 + b.abs())
    }

    #[test]
    fn coefficients_of_known_data() {
        // y = 2x + 1 exactly.
        let line = [(0.0, 1.0), (1.0, 3.0), (2.0, 5.0), (3.0, 7.0)];
        let f = fit(Model::Linear, &line).unwrap();
        assert!(close(f.coefficients[1], 2.0) && close(f.coefficients[0], 1.0));
        // The trolley: v against t, least squares by hand.
        let trolley = [
            (0.0, 0.2),
            (0.5, 2.3),
            (1.0, 5.1),
            (1.5, 7.2),
            (2.0, 9.9),
            (2.5, 12.0),
            (3.0, 14.8),
            (3.5, 17.0),
        ];
        let f = fit(Model::Linear, &trolley).unwrap();
        // Σ(t - 1.75)(v - 8.5625) / Σ(t - 1.75)² = 50.875 / 10.5, and the
        // intercept 8.5625 - 1.75 × that.
        assert!(close(f.coefficients[1], 50.875 / 10.5), "{f:?}");
        assert!(
            close(f.coefficients[0], 8.5625 - 1.75 * 50.875 / 10.5),
            "{f:?}"
        );
        let k = fit(Model::Proportional, &trolley).unwrap();
        // Σtv / Σt² = 170.75 / 35.
        assert!(close(k.coefficients[1], 170.75 / 35.0), "{k:?}");
        assert_eq!(k.coefficients[0], 0.0);
        // y = 2x² - 3x + 0.5 exactly.
        let parabola: Vec<_> = [-1.0, 0.0, 1.0, 2.0, 3.0]
            .iter()
            .map(|&x| (x, 2.0 * x * x - 3.0 * x + 0.5))
            .collect();
        let q = fit(Model::Quadratic, &parabola).unwrap();
        for (c, e) in q.coefficients.iter().zip([0.5, -3.0, 2.0]) {
            assert!(close(*c, e), "{q:?}");
        }
        assert!(close(q.at(4.0), 32.0 - 12.0 + 0.5));
    }

    #[test]
    fn an_exponential_fit() {
        // y = 3 e^(-0.5 x) exactly.
        let decay: Vec<_> = [0.0, 1.0, 2.0, 3.0, 4.0]
            .iter()
            .map(|&x| (x, 3.0 * libm::exp(-0.5 * x)))
            .collect();
        let f = fit(Model::Exponential, &decay).unwrap();
        assert!(
            close(f.coefficients[0], 3.0) && close(f.coefficients[1], -0.5),
            "{f:?}"
        );
        assert!(close(f.at(2.0), decay[2].1));
        assert_eq!(
            equation(&f, "N", "t", 3, (0.0, 4.0)),
            "N = 3.00 e^(-0.500 t)"
        );
        // A value at or below zero has no logarithm.
        assert!(fit(Model::Exponential, &[(0.0, 1.0), (1.0, 0.0)]).is_none());
    }

    #[test]
    fn a_quadratic_over_large_x() {
        let points: Vec<_> = (0..6)
            .map(|k| {
                let x = 2000.0 * k as f64;
                (x, 1e-6 * x * x + 0.5 * x + 3.0)
            })
            .collect();
        let q = fit(Model::Quadratic, &points).unwrap();
        for (c, e) in q.coefficients.iter().zip([3.0, 0.5, 1e-6]) {
            assert!((c - e).abs() <= 1e-6 * (1.0 + e.abs()), "{q:?}");
        }
    }

    #[test]
    fn too_few_points() {
        assert!(fit(Model::Linear, &[(1.0, 2.0), (1.0, 3.0)]).is_none());
        assert!(fit(Model::Quadratic, &[(1.0, 2.0), (2.0, 3.0)]).is_none());
        assert!(fit(Model::Proportional, &[(0.0, 2.0)]).is_none());
        assert!(fit(Model::Proportional, &[(2.0, 4.0)]).is_some());
    }

    #[test]
    fn numbers_and_equations() {
        assert_eq!(significant(4.7976, 3), "4.80");
        assert_eq!(significant(-0.012345, 3), "-0.0123");
        assert_eq!(significant(12345.0, 3), "12300");
        assert_eq!(significant(0.000012, 3), "1.20 times 10^(-5)");
        assert_eq!(significant(1234567.0, 2), "1.2 times 10^(6)");
        assert_eq!(significant(9.996e7, 3), "1.00 times 10^(8)");
        let f = Fitted {
            model: Model::Quadratic,
            coefficients: vec![0.5, -3.1, 2.0],
        };
        assert_eq!(
            equation(&f, "y", "x", 3, (0.0, 3.0)),
            "y = 2.00 x^2 - 3.10 x + 0.500"
        );
        // The error of the arithmetic is no term.
        let f = Fitted {
            model: Model::Linear,
            coefficients: vec![-1.11e-16, 2.0000000000000004],
        };
        assert_eq!(equation(&f, "y", "x", 3, (0.1, 0.7)), "y = 2.00 x");
        let f = Fitted {
            model: Model::Linear,
            coefficients: vec![0.0833, 4.85],
        };
        assert_eq!(equation(&f, "v", "t", 3, (0.0, 3.5)), "v = 4.85 t + 0.0833");
        let f = Fitted {
            model: Model::Proportional,
            coefficients: vec![0.0, -4.9],
        };
        assert_eq!(equation(&f, "E_k", "v", 2, (0.0, 1.0)), "\"E_k\" = -4.9 v");
        assert_eq!(symbol("("), "\"(\"");
        assert_eq!(significant(9.996, 3), "10.0");
        assert_eq!(significant(0.09996, 3), "0.100");
    }
}
