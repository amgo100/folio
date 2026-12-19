//! A formula as words to be spoken: what a screen reader says of it in an
//! editor's accessible mirror of the pages (SPEC §12.4, #164).
//!
//! The [reading](crate::reading) of a formula, its PDF alternate
//! description, is linear notation close to native math (`vec(F) = m
//! vec(a)`, `4.0 m s^(−1)`), which a screen reader spells out symbol by
//! symbol. Speech says the same tree in words, in English or Polish, as a
//! teacher reads a formula aloud:
//!
//! - letters as they are, Greek letters by name, symbols by what they
//!   mean: `v = u + a t` is "v equals u plus a t", `θ` "theta", `Δx`
//!   "capital delta x";
//! - a fraction of single tokens as "a over b", any other as "the fraction
//!   …, over …, end fraction";
//! - a power of 2 or 3 as "squared" or "cubed", any other as "to the power
//!   …", a subscript as "sub …", primes as "prime";
//! - roots, vectors, accents, sums, integrals, binomials, matrices and
//!   cases by name: "the square root of x", "vector F", "x hat", "the sum
//!   from i equals 1 to n of", "n choose k";
//! - a function's argument in parentheses after `f`, `g`, `h` or a named
//!   operator as "of": `f(x)` is "f of x", `sin(θ)` "sine of theta", while
//!   `m(v − u)` is a product, "m open bracket v minus u close bracket";
//! - numbers as they are set, in the formula's number format, and the
//!   units of a quantity by name: `9.81 m s^-2` is "9.81 metres per second
//!   squared" (Polish "9,81 metra na sekundę do kwadratu");
//! - lines separated by "; ".
//!
//! Like the reading, speech is written from the math tree alone and is at
//! most [`MAX_LEN`] bytes long.

use crate::quantity::{Number, Unit};
use crate::reading::MAX_LEN;
use crate::{Formula, MathClass, Node, NumberFormat, Quantity, Row};

/// The language a formula is spoken in.
#[derive(Debug, Copy, Clone, Eq, PartialEq, Hash, Default)]
pub enum SpeechLang {
    /// English, the default.
    #[default]
    English,
    /// Polish.
    Polish,
}

impl SpeechLang {
    /// The language of a BCP 47 tag (`en-GB`, `pl`): Polish for `pl`,
    /// English otherwise.
    pub fn from_tag(tag: &str) -> Self {
        let primary = tag.split(['-', '_']).next().unwrap_or("");
        if primary.eq_ignore_ascii_case("pl") {
            Self::Polish
        } else {
            Self::English
        }
    }
}

impl Formula {
    /// The formula as words to be spoken in `lang`, with its numbers in
    /// `format` (see the [module documentation](self)). An empty formula
    /// is the empty string.
    pub fn speech(&self, format: &NumberFormat, lang: SpeechLang) -> String {
        let mut speaker = Speaker {
            out: String::new(),
            decimal: false,
            full: false,
            format,
            lang,
        };
        for (i, line) in self.lines().iter().enumerate() {
            if i > 0 {
                speaker.mark(';');
            }
            speaker.row(&line.row);
        }
        if speaker.full {
            speaker.out.push('…');
        }
        speaker.out
    }
}

/// Writes speech.
struct Speaker<'a> {
    out: String,
    /// Whether the last word is a number's decimal comma, which the digits
    /// after it join.
    decimal: bool,
    /// Whether the speech reached [`MAX_LEN`].
    full: bool,
    format: &'a NumberFormat,
    lang: SpeechLang,
}

impl Speaker<'_> {
    /// The English or the Polish words.
    fn pick<'w>(&self, en: &'w str, pl: &'w str) -> &'w str {
        match self.lang {
            SpeechLang::English => en,
            SpeechLang::Polish => pl,
        }
    }

    /// Says words, after a space.
    fn say(&mut self, words: &str) {
        let words = words.trim();
        self.decimal = false;
        if self.full || words.is_empty() {
            return;
        }
        // Room for the ellipsis that ends a formula cut short.
        if self.out.len() + words.len() + 1 + '…'.len_utf8() > MAX_LEN {
            self.full = true;
            return;
        }
        if !self.out.is_empty() && !self.out.ends_with(' ') {
            self.out.push(' ');
        }
        let mut parts = words.split_whitespace();
        if let Some(first) = parts.next() {
            self.out.push_str(first);
            for part in parts {
                self.out.push(' ');
                self.out.push_str(part);
            }
        }
    }

    /// Says a pair of words in the language spoken.
    fn word(&mut self, en: &str, pl: &str) {
        let words = self.pick(en, pl).to_owned();
        self.say(&words);
    }

    /// Says a punctuation mark glued to the word before it.
    fn mark(&mut self, mark: char) {
        self.decimal = false;
        if !self.full && self.out.len() + 1 + '…'.len_utf8() <= MAX_LEN {
            let trimmed = self.out.trim_end().len();
            self.out.truncate(trimmed);
            self.out.push(mark);
        }
    }

    /// The nodes of a row, in order: a function's argument in parentheses
    /// after a letter or an operator is said as "of" it.
    fn row(&mut self, row: &Row) {
        let nodes = crate::quantity::format_numbers(row.nodes(), self.format);
        let mut previous: Option<&Node> = None;
        for node in nodes.iter() {
            if self.full {
                return;
            }
            if let (Some(before), Node::Delimited(delimited)) = (previous, node)
                && delimited.open == Some('(')
                && delimited.close == Some(')')
                && takes_argument(before)
            {
                self.word("of", "od");
                self.part(&delimited.body);
            } else {
                self.node(node);
            }
            if !matches!(node, Node::Symbol(atom) if atom.class == MathClass::Space) {
                previous = Some(node);
            }
        }
    }

    /// A row that is part of something larger: said as it is where it is
    /// one token, else followed by `end` so that the listener hears where
    /// it stops.
    fn part_ended(&mut self, row: &Row, end_en: &str, end_pl: &str) {
        let simple = is_simple(row);
        self.row(row);
        if !simple {
            self.mark(',');
            self.word(end_en, end_pl);
        }
    }

    /// A row said as it is, a part of a larger node.
    fn part(&mut self, row: &Row) {
        self.row(row);
    }

    fn node(&mut self, node: &Node) {
        match node {
            Node::Ident(atom) => {
                let words = letters(&atom.text, self.lang);
                self.say(&words);
            }
            Node::Text(atom) => self.say(&atom.text),
            // A comma between numbers that is their decimal marker.
            Node::Number(atom) if atom.text == "," => {
                self.mark(',');
                self.decimal = true;
            }
            Node::Number(atom) => {
                let digits: String = atom
                    .text
                    .chars()
                    .filter(|c| !c.is_whitespace() && *c != self.format.group_separator)
                    .collect();
                if let Some(rest) = digits.strip_prefix(['−', '-']) {
                    self.word("minus", "minus");
                    self.say(rest);
                } else if self.decimal {
                    // The digits after a decimal comma written apart.
                    self.decimal = false;
                    if !self.full && self.out.len() + digits.len() + '…'.len_utf8() <= MAX_LEN {
                        self.out.push_str(&digits);
                    } else {
                        self.full = true;
                    }
                } else {
                    self.say(&digits);
                }
            }
            Node::Symbol(atom) => self.symbol(&atom.text, atom.class),
            Node::Middle(atom) => self.symbol(&atom.text, atom.class),
            Node::Operator(op) => {
                let (en, pl) = operator_words(&op.name);
                match (en, pl) {
                    (Some(en), Some(pl)) => self.word(en, pl),
                    _ => self.say(&op.name),
                }
            }
            Node::Differential(_) => self.say("d"),
            Node::Frac(frac) => {
                if is_simple(&frac.num) && is_simple(&frac.den) {
                    self.part(&frac.num);
                    self.word("over", "przez");
                    self.part(&frac.den);
                } else {
                    self.word("the fraction", "ułamek");
                    self.part(&frac.num);
                    self.mark(',');
                    self.word("over", "przez");
                    self.part_ended(&frac.den, "end fraction", "koniec ułamka");
                }
            }
            Node::Attach(attach) => {
                if attach.pre_sub.is_some() || attach.pre_sup.is_some() {
                    // Isotopes: the mass number and the atomic number.
                    if let Some(sup) = &attach.pre_sup {
                        self.word("superscript", "indeks górny");
                        self.part(sup);
                    }
                    if let Some(sub) = &attach.pre_sub {
                        self.word("subscript", "indeks dolny");
                        self.part(sub);
                    }
                }
                self.part(&attach.base);
                match attach.primes {
                    0 => {}
                    1 => self.word("prime", "prim"),
                    2 => self.word("double prime", "bis"),
                    n => {
                        let words = match self.lang {
                            SpeechLang::English => format!("{n} primes"),
                            SpeechLang::Polish => format!("{n} primy"),
                        };
                        self.say(&words);
                    }
                }
                if let Some(sub) = &attach.sub {
                    self.word("sub", "indeks");
                    self.part_ended(sub, "end sub", "koniec indeksu");
                }
                if let Some(sup) = &attach.sup {
                    self.power(sup);
                }
            }
            Node::Nary(nary) => {
                let (en, pl) = match nary.op {
                    '∑' => ("the sum", "suma"),
                    '∏' => ("the product", "iloczyn"),
                    '∫' => ("the integral", "całka"),
                    '∬' => ("the double integral", "całka podwójna"),
                    '∭' => ("the triple integral", "całka potrójna"),
                    '∮' => ("the contour integral", "całka krzywoliniowa"),
                    '⋃' => ("the union", "suma"),
                    '⋂' => ("the intersection", "przecięcie"),
                    _ => ("", ""),
                };
                if en.is_empty() {
                    let mut buf = [0; 4];
                    self.say(nary.op.encode_utf8(&mut buf));
                } else {
                    self.word(en, pl);
                }
                if let Some(sub) = &nary.sub {
                    self.word("from", "od");
                    self.part(sub);
                }
                if let Some(sup) = &nary.sup {
                    self.word("to", "do");
                    self.part(sup);
                }
                self.word("of", "z");
            }
            Node::Root(root) => {
                match &root.index {
                    None => self.word("the square root of", "pierwiastek kwadratowy z"),
                    Some(index) if is_number(index, "3") => {
                        self.word("the cube root of", "pierwiastek sześcienny z");
                    }
                    Some(index) => {
                        self.word("the root of index", "pierwiastek stopnia");
                        self.part(index);
                        self.word("of", "z");
                    }
                }
                self.part_ended(&root.radicand, "end root", "koniec pierwiastka");
            }
            Node::Delimited(delimited) => {
                self.delimited(delimited.open, &delimited.body, delimited.close)
            }
            Node::Matrix(matrix) => {
                let (en, pl) = match matrix.open {
                    Some('|') => ("the determinant", "wyznacznik"),
                    _ => ("the matrix", "macierz"),
                };
                self.word(en, pl);
                for (i, cells) in matrix.rows.iter().enumerate() {
                    if i > 0 {
                        self.mark(';');
                    }
                    let words = match self.lang {
                        SpeechLang::English => format!("row {}:", i + 1),
                        SpeechLang::Polish => format!("wiersz {}:", i + 1),
                    };
                    self.say(&words);
                    for (j, cell) in cells.iter().enumerate() {
                        if j > 0 {
                            self.mark(',');
                        }
                        self.row(cell);
                    }
                }
                self.mark(',');
                self.word("end matrix", "koniec macierzy");
            }
            Node::Cases(cases) => {
                self.word("cases:", "przypadki:");
                for (i, case) in cases.cases.iter().enumerate() {
                    if i > 0 {
                        self.mark(';');
                    }
                    self.row(case);
                }
                self.mark(',');
                self.word("end cases", "koniec przypadków");
            }
            Node::Accent(accent) => {
                let (en, pl) = accent_words(accent.accent);
                if en == "vector" {
                    self.word("vector", "wektor");
                    self.part(&accent.base);
                } else {
                    self.part(&accent.base);
                    self.word(en, pl);
                }
            }
            Node::Vector(vector) => {
                if vector.unit {
                    self.word("unit vector", "wersor");
                } else {
                    self.word("vector", "wektor");
                }
                self.part(&vector.base);
            }
            Node::Decoration(decoration) => {
                self.part(&decoration.body);
                let (en, pl) = match decoration.kind {
                    crate::DecorationKind::Overline => ("bar", "z kreską"),
                    crate::DecorationKind::Underline => ("underlined", "podkreślone"),
                    _ => ("", ""),
                };
                self.word(en, pl);
                if let Some(annotation) = &decoration.annotation {
                    self.word("labelled", "z opisem");
                    self.part(annotation);
                }
            }
            Node::Styled(styled) => self.row(&styled.body),
            Node::Binom(binom) => {
                self.part(&binom.upper);
                self.word("choose", "nad");
                self.part(&binom.lower);
            }
            Node::Cancel(cancel) => {
                self.word("cancelled", "skreślone");
                self.part_ended(&cancel.body, "end cancel", "koniec skreślenia");
            }
            Node::Boxed(boxed) => self.row(&boxed.body),
            Node::Limits(limits) => self.row(&limits.body),
            Node::Phantom(_) | Node::AlignPoint(_) => {}
            Node::Quantity(quantity) => self.quantity(quantity),
            Node::Script(script) => self.row(&script.body),
        }
    }

    /// A power: "squared", "cubed", or "to the power …".
    fn power(&mut self, sup: &Row) {
        if is_number(sup, "2") {
            self.word("squared", "do kwadratu");
        } else if is_number(sup, "3") {
            self.word("cubed", "do sześcianu");
        } else if is_symbol(sup, "′") || is_symbol(sup, "'") {
            self.word("prime", "prim");
        } else if is_symbol(sup, "∗") || is_symbol(sup, "*") {
            self.word("star", "z gwiazdką");
        } else {
            self.word("to the power", "do potęgi");
            self.part_ended(sup, "end power", "koniec potęgi");
        }
    }

    /// A body between delimiters: parentheses around one token are left
    /// unsaid, others said as brackets; bars as an absolute value.
    fn delimited(&mut self, open: Option<char>, body: &Row, close: Option<char>) {
        match (open, close) {
            (Some('|'), Some('|')) => {
                self.word("the absolute value of", "wartość bezwzględna z");
                self.part_ended(body, "end absolute value", "koniec wartości bezwzględnej");
            }
            (Some('‖'), Some('‖')) => {
                self.word("the norm of", "norma");
                self.part_ended(body, "end norm", "koniec normy");
            }
            (Some('('), Some(')')) if is_simple(body) => self.row(body),
            _ => {
                if open.is_some() {
                    self.word("open bracket", "otwórz nawias");
                }
                self.row(body);
                if close.is_some() {
                    self.word("close bracket", "zamknij nawias");
                }
            }
        }
    }

    /// A symbol by what it means, or as it is.
    fn symbol(&mut self, text: &str, class: MathClass) {
        if class == MathClass::Space {
            return;
        }
        if let Some((en, pl)) = symbol_words(text) {
            self.word(en, pl);
            return;
        }
        match text {
            "," | ";" | ":" | "." | "!" => {
                let c = text.chars().next().unwrap_or(',');
                if text == "!" {
                    self.word("factorial", "silnia");
                } else {
                    self.mark(c);
                }
            }
            "(" | "[" | "{" | "⟨" => self.word("open bracket", "otwórz nawias"),
            ")" | "]" | "}" | "⟩" => self.word("close bracket", "zamknij nawias"),
            _ => {
                let words = letters(text, self.lang);
                self.say(&words);
            }
        }
    }

    /// A quantity: its value, uncertainty and unit, in words.
    fn quantity(&mut self, quantity: &Quantity) {
        if let Some(value) = &quantity.value {
            self.number(value);
        }
        if let Some(pm) = &quantity.pm {
            self.word("plus or minus", "plus minus");
            self.number(pm);
        }
        if let Some(unit) = &quantity.unit {
            let count = quantity.value.as_ref().map(count);
            let words = unit_words(unit, count, self.lang);
            self.say(&words);
        }
    }

    /// A number in the formula's number format, with its power of ten.
    fn number(&mut self, number: &Number) {
        if number.negative {
            self.word("minus", "minus");
        }
        let mut digits = number.int.to_string();
        if !number.frac.is_empty() {
            digits.push(self.format.decimal_marker);
            digits.push_str(&number.frac);
        }
        self.say(&digits);
        if let Some(exponent) = number.exponent {
            self.word("times ten to the power", "razy dziesięć do potęgi");
            let words = if exponent < 0 {
                format!(
                    "{} {}",
                    self.pick("minus", "minus"),
                    exponent.unsigned_abs()
                )
            } else {
                exponent.to_string()
            };
            self.say(&words);
        }
    }
}

/// How many a number counts, for the grammar of the unit after it.
#[derive(Debug, Copy, Clone, Eq, PartialEq)]
enum Count {
    /// Exactly one.
    One,
    /// A whole number whose Polish noun takes the nominative plural (2–4,
    /// 22–24, …).
    Few,
    /// Any other whole number.
    Many,
    /// A number with a fractional part or a power of ten.
    Fraction,
}

fn count(number: &Number) -> Count {
    if !number.frac.is_empty() || number.exponent.is_some() {
        return Count::Fraction;
    }
    let int = number.int.as_str();
    if int == "1" && !number.negative {
        return Count::One;
    }
    let last = int.bytes().last().unwrap_or(b'0');
    let tens = int.len() >= 2 && int.as_bytes()[int.len() - 2] == b'1';
    if matches!(last, b'2'..=b'4') && !tens {
        Count::Few
    } else {
        Count::Many
    }
}

/// A unit in words: its factors with positive powers, then "per" those
/// with negative ones. The first is in the number the count asks for.
fn unit_words(unit: &Unit, count: Option<Count>, lang: SpeechLang) -> String {
    let mut out: Vec<String> = Vec::new();
    let positive: Vec<_> = unit.factors.iter().filter(|f| f.power > 0).collect();
    let negative: Vec<_> = unit.factors.iter().filter(|f| f.power < 0).collect();
    for (i, factor) in positive.iter().enumerate() {
        // Only the last unit before "per" takes the number of the count:
        // "newton metres", "niutonometry".
        let form = if i + 1 == positive.len() {
            count.map_or(Form::Singular, |c| Form::after(c, lang))
        } else {
            Form::Singular
        };
        out.push(unit_name(&factor.symbol, form, lang));
        if let Some(power) = power_words(factor.power, lang) {
            out.push(power);
        }
    }
    if !negative.is_empty() {
        for factor in negative {
            out.push(
                match lang {
                    SpeechLang::English => "per",
                    SpeechLang::Polish => "na",
                }
                .to_owned(),
            );
            let form = match lang {
                SpeechLang::English => Form::Singular,
                SpeechLang::Polish => Form::Accusative,
            };
            out.push(unit_name(&factor.symbol, form, lang));
            if let Some(power) = power_words(-factor.power, lang) {
                out.push(power);
            }
        }
    }
    out.join(" ")
}

/// The words for a unit's power: none for 1.
fn power_words(power: i32, lang: SpeechLang) -> Option<String> {
    Some(match (power, lang) {
        (1, _) => return None,
        (2, SpeechLang::English) => "squared".to_owned(),
        (3, SpeechLang::English) => "cubed".to_owned(),
        (2, SpeechLang::Polish) => "do kwadratu".to_owned(),
        (3, SpeechLang::Polish) => "do sześcianu".to_owned(),
        (n, SpeechLang::English) => format!("to the power {n}"),
        (n, SpeechLang::Polish) => format!("do potęgi {n}"),
    })
}

/// The grammatical form of a unit's name.
#[derive(Debug, Copy, Clone, Eq, PartialEq)]
enum Form {
    Singular,
    /// English plural; Polish nominative plural (2–4).
    Plural,
    /// Polish genitive plural (5 and more).
    GenitivePlural,
    /// Polish genitive singular (a fraction).
    GenitiveSingular,
    /// Polish accusative singular (after "na").
    Accusative,
}

impl Form {
    fn after(count: Count, lang: SpeechLang) -> Self {
        match (lang, count) {
            (_, Count::One) => Self::Singular,
            (SpeechLang::English, _) => Self::Plural,
            (SpeechLang::Polish, Count::Few) => Self::Plural,
            (SpeechLang::Polish, Count::Many) => Self::GenitivePlural,
            (SpeechLang::Polish, Count::Fraction) => Self::GenitiveSingular,
        }
    }
}

/// A unit's English name and its Polish forms: nominative singular,
/// genitive singular, nominative plural, genitive plural, accusative
/// singular.
type UnitName = (&'static str, [&'static str; 5]);

/// The units named in words, by symbol.
const UNITS: &[(&str, UnitName)] = &[
    ("m", ("metre", ["metr", "metra", "metry", "metrów", "metr"])),
    ("g", ("gram", ["gram", "grama", "gramy", "gramów", "gram"])),
    (
        "s",
        (
            "second",
            ["sekunda", "sekundy", "sekundy", "sekund", "sekundę"],
        ),
    ),
    (
        "A",
        ("ampere", ["amper", "ampera", "ampery", "amperów", "amper"]),
    ),
    (
        "K",
        (
            "kelvin",
            ["kelwin", "kelwina", "kelwiny", "kelwinów", "kelwin"],
        ),
    ),
    ("mol", ("mole", ["mol", "mola", "mole", "moli", "mol"])),
    (
        "cd",
        (
            "candela",
            ["kandela", "kandeli", "kandele", "kandeli", "kandelę"],
        ),
    ),
    (
        "N",
        (
            "newton",
            ["niuton", "niutona", "niutony", "niutonów", "niuton"],
        ),
    ),
    ("J", ("joule", ["dżul", "dżula", "dżule", "dżuli", "dżul"])),
    ("W", ("watt", ["wat", "wata", "waty", "watów", "wat"])),
    (
        "Pa",
        (
            "pascal",
            ["paskal", "paskala", "paskale", "paskali", "paskal"],
        ),
    ),
    (
        "Hz",
        ("hertz", ["herc", "herca", "herce", "herców", "herc"]),
    ),
    (
        "C",
        (
            "coulomb",
            ["kulomb", "kulomba", "kulomby", "kulombów", "kulomb"],
        ),
    ),
    ("V", ("volt", ["wolt", "wolta", "wolty", "woltów", "wolt"])),
    ("Ω", ("ohm", ["om", "oma", "omy", "omów", "om"])),
    (
        "F",
        ("farad", ["farad", "farada", "farady", "faradów", "farad"]),
    ),
    (
        "T",
        ("tesla", ["tesla", "tesli", "tesle", "tesli", "teslę"]),
    ),
    (
        "Wb",
        ("weber", ["weber", "webera", "webery", "weberów", "weber"]),
    ),
    ("H", ("henry", ["henr", "henra", "henry", "henrów", "henr"])),
    (
        "S",
        (
            "siemens",
            ["simens", "simensa", "simensy", "simensów", "simens"],
        ),
    ),
    (
        "Bq",
        (
            "becquerel",
            ["bekerel", "bekerela", "bekerele", "bekereli", "bekerel"],
        ),
    ),
    ("Gy", ("gray", ["grej", "greja", "greje", "grejów", "grej"])),
    (
        "Sv",
        (
            "sievert",
            ["siwert", "siwerta", "siwerty", "siwertów", "siwert"],
        ),
    ),
    (
        "eV",
        (
            "electronvolt",
            [
                "elektronowolt",
                "elektronowolta",
                "elektronowolty",
                "elektronowoltów",
                "elektronowolt",
            ],
        ),
    ),
    ("L", ("litre", ["litr", "litra", "litry", "litrów", "litr"])),
    ("l", ("litre", ["litr", "litra", "litry", "litrów", "litr"])),
    (
        "min",
        ("minute", ["minuta", "minuty", "minuty", "minut", "minutę"]),
    ),
    (
        "h",
        (
            "hour",
            ["godzina", "godziny", "godziny", "godzin", "godzinę"],
        ),
    ),
    (
        "rad",
        (
            "radian",
            ["radian", "radiana", "radiany", "radianów", "radian"],
        ),
    ),
    (
        "sr",
        (
            "steradian",
            [
                "steradian",
                "steradiana",
                "steradiany",
                "steradianów",
                "steradian",
            ],
        ),
    ),
    (
        "u",
        (
            "atomic mass unit",
            [
                "jednostka masy atomowej",
                "jednostki masy atomowej",
                "jednostki masy atomowej",
                "jednostek masy atomowej",
                "jednostkę masy atomowej",
            ],
        ),
    ),
    (
        "°C",
        (
            "degree Celsius",
            [
                "stopień Celsjusza",
                "stopnia Celsjusza",
                "stopnie Celsjusza",
                "stopni Celsjusza",
                "stopień Celsjusza",
            ],
        ),
    ),
    (
        "°",
        (
            "degree",
            ["stopień", "stopnia", "stopnie", "stopni", "stopień"],
        ),
    ),
    (
        "Å",
        (
            "ångström",
            [
                "angstrem",
                "angstrema",
                "angstremy",
                "angstremów",
                "angstrem",
            ],
        ),
    ),
    (
        "%",
        (
            "percent",
            ["procent", "procenta", "procent", "procent", "procent"],
        ),
    ),
];

/// The SI prefixes in words: English and Polish.
const PREFIXES: &[(&str, &str, &str)] = &[
    ("Q", "quetta", "kwetta"),
    ("R", "ronna", "ronna"),
    ("Y", "yotta", "jotta"),
    ("Z", "zetta", "zetta"),
    ("E", "exa", "eksa"),
    ("P", "peta", "peta"),
    ("T", "tera", "tera"),
    ("G", "giga", "giga"),
    ("M", "mega", "mega"),
    ("k", "kilo", "kilo"),
    ("h", "hecto", "hekto"),
    ("da", "deca", "deka"),
    ("d", "deci", "decy"),
    ("c", "centi", "centy"),
    ("m", "milli", "mili"),
    ("µ", "micro", "mikro"),
    ("n", "nano", "nano"),
    ("p", "pico", "piko"),
    ("f", "femto", "femto"),
    ("a", "atto", "atto"),
    ("z", "zepto", "zepto"),
    ("y", "yocto", "jokto"),
    ("r", "ronto", "ronto"),
    ("q", "quecto", "kwekto"),
];

/// A unit's name in a form: the unit's own name where the symbol is one,
/// else a prefix's and a unit's, else the symbol as it is.
fn unit_name(symbol: &str, form: Form, lang: SpeechLang) -> String {
    let named = |symbol: &str| UNITS.iter().find(|(s, _)| *s == symbol).map(|(_, n)| *n);
    let say = |(en, pl): UnitName| -> String {
        match lang {
            SpeechLang::English => match form {
                Form::Singular | Form::Accusative => en.to_owned(),
                _ => english_plural(en),
            },
            SpeechLang::Polish => match form {
                Form::Singular => pl[0],
                Form::GenitiveSingular => pl[1],
                Form::Plural => pl[2],
                Form::GenitivePlural => pl[3],
                Form::Accusative => pl[4],
            }
            .to_owned(),
        }
    };
    if let Some(name) = named(symbol) {
        return say(name);
    }
    for (prefix, en, pl) in PREFIXES {
        if let Some(rest) = symbol.strip_prefix(prefix)
            && let Some(name) = named(rest)
        {
            let prefix = match lang {
                SpeechLang::English => en,
                SpeechLang::Polish => pl,
            };
            return format!("{prefix}{}", say(name));
        }
    }
    symbol.to_owned()
}

/// An English unit name in the plural: "metres", "degrees Celsius".
fn english_plural(name: &str) -> String {
    match name {
        "hertz" | "siemens" | "percent" => name.to_owned(),
        "henry" => "henries".to_owned(),
        "degree Celsius" => "degrees Celsius".to_owned(),
        "atomic mass unit" => "atomic mass units".to_owned(),
        _ => format!("{name}s"),
    }
}

/// Words for a symbol by what it means.
fn symbol_words(text: &str) -> Option<(&'static str, &'static str)> {
    Some(match text {
        "=" => ("equals", "równa się"),
        "≠" => ("is not equal to", "jest różne od"),
        "+" => ("plus", "plus"),
        "−" | "-" => ("minus", "minus"),
        "±" => ("plus or minus", "plus minus"),
        "∓" => ("minus or plus", "minus plus"),
        "×" | "⋅" | "·" => ("times", "razy"),
        "÷" | "/" => ("divided by", "podzielić przez"),
        "<" => ("is less than", "jest mniejsze od"),
        ">" => ("is greater than", "jest większe od"),
        "≤" => ("is less than or equal to", "jest mniejsze lub równe"),
        "≥" => ("is greater than or equal to", "jest większe lub równe"),
        "≈" => ("is approximately equal to", "jest w przybliżeniu równe"),
        "∝" => ("is proportional to", "jest proporcjonalne do"),
        "≡" => ("is identical to", "jest tożsamościowo równe"),
        "∼" | "~" => ("is similar to", "jest rzędu"),
        "→" | "⟶" => ("goes to", "dąży do"),
        "⇒" => ("implies", "implikuje"),
        "⇔" => ("if and only if", "wtedy i tylko wtedy, gdy"),
        "⇌" => ("is in equilibrium with", "w równowadze z"),
        "∞" => ("infinity", "nieskończoność"),
        "∂" => ("partial", "cząstkowe"),
        "∇" => ("del", "nabla"),
        "∈" => ("is in", "należy do"),
        "∉" => ("is not in", "nie należy do"),
        "⊂" => ("is a subset of", "jest podzbiorem"),
        "∪" => ("union", "suma"),
        "∩" => ("intersection", "przecięcie"),
        "°" => ("degrees", "stopni"),
        "′" => ("prime", "prim"),
        "%" => ("percent", "procent"),
        "…" | "⋯" => ("and so on", "i tak dalej"),
        "∠" => ("angle", "kąt"),
        "⊥" => ("is perpendicular to", "jest prostopadłe do"),
        "∥" => ("is parallel to", "jest równoległe do"),
        _ => return None,
    })
}

/// Words for a named operator: "sine", "the natural log of".
fn operator_words(name: &str) -> (Option<&'static str>, Option<&'static str>) {
    let (en, pl) = match name {
        "sin" => ("sine", "sinus"),
        "cos" => ("cosine", "cosinus"),
        "tan" => ("tan", "tangens"),
        "cot" => ("cot", "cotangens"),
        "sec" => ("sec", "secans"),
        "csc" => ("cosec", "cosecans"),
        "arcsin" => ("arc sine", "arcus sinus"),
        "arccos" => ("arc cosine", "arcus cosinus"),
        "arctan" => ("arc tan", "arcus tangens"),
        "sinh" => ("hyperbolic sine", "sinus hiperboliczny"),
        "cosh" => ("hyperbolic cosine", "cosinus hiperboliczny"),
        "tanh" => ("hyperbolic tan", "tangens hiperboliczny"),
        "ln" => ("the natural log", "logarytm naturalny"),
        "log" => ("log", "logarytm"),
        "lg" => ("log", "logarytm dziesiętny"),
        "exp" => ("exp", "eksponens"),
        "lim" => ("the limit", "granica"),
        "max" => ("the maximum", "maksimum"),
        "min" => ("the minimum", "minimum"),
        "det" => ("the determinant", "wyznacznik"),
        _ => return (None, None),
    };
    (Some(en), Some(pl))
}

/// Words for an accent over a base, said after it ("x hat"), or "vector"
/// for an arrow, said before it.
fn accent_words(accent: char) -> (&'static str, &'static str) {
    match accent {
        '\u{302}' => ("hat", "z daszkiem"),
        '\u{303}' => ("tilde", "z tyldą"),
        '\u{304}' | '\u{305}' => ("bar", "z kreską"),
        '\u{307}' => ("dot", "z kropką"),
        '\u{308}' => ("double dot", "z dwiema kropkami"),
        '\u{20DB}' => ("triple dot", "z trzema kropkami"),
        '\u{20D7}' => ("vector", "wektor"),
        '\u{306}' => ("breve", "z łuczkiem"),
        '\u{30C}' => ("check", "z haczkiem"),
        _ => ("accent", "z akcentem"),
    }
}

/// Letters by name where they are Greek, as they are otherwise.
fn letters(text: &str, lang: SpeechLang) -> String {
    let mut out: Vec<String> = Vec::new();
    let mut plain = String::new();
    for c in text.chars() {
        match greek(c, lang) {
            Some(name) => {
                if !plain.is_empty() {
                    out.push(std::mem::take(&mut plain));
                }
                out.push(name);
            }
            None => plain.push(c),
        }
    }
    if !plain.is_empty() {
        out.push(plain);
    }
    out.join(" ")
}

/// A Greek letter's name: "theta", "capital delta" ("delta", "wielka
/// delta" in Polish).
fn greek(c: char, lang: SpeechLang) -> Option<String> {
    const NAMES: [(&str, &str); 24] = [
        ("alpha", "alfa"),
        ("beta", "beta"),
        ("gamma", "gamma"),
        ("delta", "delta"),
        ("epsilon", "epsilon"),
        ("zeta", "dzeta"),
        ("eta", "eta"),
        ("theta", "theta"),
        ("iota", "jota"),
        ("kappa", "kappa"),
        ("lambda", "lambda"),
        ("mu", "mi"),
        ("nu", "ni"),
        ("xi", "ksi"),
        ("omicron", "omikron"),
        ("pi", "pi"),
        ("rho", "ro"),
        ("sigma", "sigma"),
        ("tau", "tau"),
        ("upsilon", "ypsilon"),
        ("phi", "fi"),
        ("chi", "chi"),
        ("psi", "psi"),
        ("omega", "omega"),
    ];
    let (index, capital) = match c {
        'α'..='ρ' => (c as usize - 'α' as usize, false),
        // Final sigma sits between rho and sigma.
        'ς' => (17, false),
        'σ'..='ω' => (c as usize - 'α' as usize - 1, false),
        'Α'..='Ρ' => (c as usize - 'Α' as usize, true),
        'Σ'..='Ω' => (c as usize - 'Α' as usize - 1, true),
        'ϑ' => (7, false),
        'ϕ' => (20, false),
        'ϵ' => (4, false),
        'ϱ' => (16, false),
        'ϖ' => (15, false),
        _ => return None,
    };
    let (en, pl) = NAMES.get(index)?;
    Some(match (lang, capital) {
        (SpeechLang::English, false) => (*en).to_owned(),
        (SpeechLang::English, true) => format!("capital {en}"),
        (SpeechLang::Polish, false) => (*pl).to_owned(),
        (SpeechLang::Polish, true) => format!("wielka {pl}"),
    })
}

/// Whether a node is followed by its argument in parentheses, said "of":
/// a function's letter (`f`, `g`, `h`) or a named operator.
fn takes_argument(node: &Node) -> bool {
    match node {
        // The letters that name functions; any other letter before
        // parentheses multiplies them: `m(v − u)`.
        Node::Ident(atom) => matches!(atom.text.as_str(), "f" | "g" | "h"),
        Node::Operator(_) => true,
        Node::Attach(attach) => {
            attach.sup.is_none() && matches!(attach.base.nodes(), [node] if takes_argument(node))
        }
        _ => false,
    }
}

/// Whether a row is one number with these digits.
fn is_number(row: &Row, digits: &str) -> bool {
    matches!(row.nodes(), [Node::Number(atom)] if atom.text == digits)
}

/// Whether a row is one symbol with this text.
fn is_symbol(row: &Row, text: &str) -> bool {
    matches!(row.nodes(), [Node::Symbol(atom) | Node::Ident(atom)] if atom.text == text)
}

/// Whether a row is said as one token, which needs no end marker.
fn is_simple(row: &Row) -> bool {
    match row.nodes() {
        [node] => match node {
            Node::Number(_) | Node::Ident(_) | Node::Text(_) | Node::Symbol(_) => true,
            Node::Vector(vector) => is_simple(&vector.base),
            Node::Accent(accent) => is_simple(&accent.base),
            Node::Styled(styled) => is_simple(&styled.body),
            Node::Boxed(boxed) => is_simple(&boxed.body),
            Node::Script(script) => is_simple(&script.body),
            Node::Limits(limits) => is_simple(&limits.body),
            Node::Delimited(delimited) => {
                delimited.open == Some('(')
                    && delimited.close == Some(')')
                    && is_simple(&delimited.body)
            }
            _ => false,
        },
        _ => false,
    }
}

#[cfg(test)]
mod tests {
    use std::sync::Arc;

    use folio_syntax::Span;

    use super::*;
    use crate::tex;

    fn say(latex: &str) -> String {
        let formula = tex::parse(latex, Span::detached(), 256).unwrap();
        formula.speech(&NumberFormat::POINT, SpeechLang::English)
    }

    fn mow(latex: &str) -> String {
        let formula = tex::parse(latex, Span::detached(), 256).unwrap();
        formula.speech(&NumberFormat::COMMA, SpeechLang::Polish)
    }

    fn quantity(value: &str, unit: &str) -> Formula {
        let quantity = Quantity {
            value: Some(Number::parse(value).unwrap()),
            pm: None,
            unit: Some(Unit::parse(unit).unwrap()),
            span: Span::detached(),
        };
        Formula::row(
            Row::new([Node::Quantity(Arc::new(quantity))]),
            Span::detached(),
        )
    }

    #[test]
    fn operators_and_letters_are_words() {
        assert_eq!(say("v = u + a t"), "v equals u plus a t");
        assert_eq!(say("x \\le -1"), "x is less than or equal to minus 1");
        assert_eq!(say("\\Delta x = \\theta"), "capital delta x equals theta");
        assert_eq!(say("f(x) = \\sin(\\theta)"), "f of x equals sine of theta");
        assert_eq!(say("2 (a + b)"), "2 open bracket a plus b close bracket");
        assert_eq!(
            say("F t = m(v - u)"),
            "F t equals m open bracket v minus u close bracket"
        );
    }

    #[test]
    fn fractions_powers_and_roots_are_named() {
        assert_eq!(say("\\frac{a}{b}"), "a over b");
        assert_eq!(
            say("a = \\frac{v - u}{t}"),
            "a equals the fraction v minus u, over t"
        );
        assert_eq!(say("\\frac{1}{2} m v^2"), "1 over 2 m v squared");
        assert_eq!(say("x^{n+1}"), "x to the power n plus 1, end power");
        assert_eq!(say("x_i"), "x sub i");
        assert_eq!(say("\\sqrt{x}"), "the square root of x");
        assert_eq!(
            say("\\sqrt[3]{x + 1}"),
            "the cube root of x plus 1, end root"
        );
        assert_eq!(say("y'"), "y prime");
    }

    #[test]
    fn vectors_sums_and_binomials_are_named() {
        assert_eq!(say("\\vec{F} = m \\vec{a}"), "vector F equals m vector a");
        assert_eq!(say("\\hat{\\theta}"), "theta hat");
        assert_eq!(say("\\sum_{i=1}^n i"), "the sum from i equals 1 to n of i");
        assert_eq!(say("\\binom{n}{k}"), "n choose k");
        assert_eq!(say("\\left| x \\right|"), "the absolute value of x");
    }

    #[test]
    fn quantities_say_their_units() {
        let en =
            |v: &str, u: &str| quantity(v, u).speech(&NumberFormat::POINT, SpeechLang::English);
        assert_eq!(en("9.81", "m s^-2"), "9.81 metres per second squared");
        assert_eq!(en("1", "kg"), "1 kilogram");
        assert_eq!(en("4.0", "m s^-1"), "4.0 metres per second");
        assert_eq!(en("85", "kg"), "85 kilograms");
        assert_eq!(
            en("6.02e23", "mol^-1"),
            "6.02 times ten to the power 23 per mole"
        );
        assert_eq!(en("12", "kohm"), "12 kiloohms");
        let pl = |v: &str, u: &str| quantity(v, u).speech(&NumberFormat::COMMA, SpeechLang::Polish);
        assert_eq!(pl("9.81", "m s^-2"), "9,81 metra na sekundę do kwadratu");
        assert_eq!(pl("25", "m^3"), "25 metrów do sześcianu");
        assert_eq!(pl("1", "kg"), "1 kilogram");
        assert_eq!(pl("3", "N"), "3 niutony");
        assert_eq!(pl("25", "J"), "25 dżuli");
    }

    #[test]
    fn polish_is_spoken_in_polish() {
        assert_eq!(mow("v = u + a t"), "v równa się u plus a t");
        assert_eq!(
            mow("\\vec{F} = m \\vec{a}"),
            "wektor F równa się m wektor a"
        );
        assert_eq!(mow("x^2"), "x do kwadratu");
        // A comma between numbers is a decimal comma; a comma between
        // cells is not.
        assert_eq!(
            mow("\\begin{pmatrix} 1 & 2 \\end{pmatrix}"),
            "macierz wiersz 1: 1, 2, koniec macierzy"
        );
        assert_eq!(SpeechLang::from_tag("pl-PL"), SpeechLang::Polish);
        assert_eq!(SpeechLang::from_tag("en-GB"), SpeechLang::English);
    }

    #[test]
    fn lines_are_separated() {
        assert_eq!(say("a &= b \\\\ c &= d"), "a equals b; c equals d");
    }

    #[test]
    fn a_long_formula_is_cut_short() {
        let line = "a + ".repeat(2000);
        let latex = format!("{line} b \\\\ ").repeat(20);
        let speech = say(&latex);
        assert!(speech.len() <= MAX_LEN, "{}", speech.len());
        assert!(speech.ends_with('…'));
        assert!(!speech.contains(";;"));
    }
}
