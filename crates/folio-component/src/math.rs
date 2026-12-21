//! The maths extension point (SPEC §3.2, §8.4): *maths functions*, which a
//! component declares and a formula calls (`units.qty(9.81, "m s^-2")`,
//! `chem.ce("H2O")`), each answering ordinary nodes of the core's maths
//! tree, with what speech says for them.
//!
//! A function is plain data in and out: the core reads its arguments by
//! the kinds its parameters declare ([`MathParamKind`]), calls
//! [`Component::math`](crate::Component::math) and puts the [`MathNode`]s
//! it answers in the formula, with each maths argument's own row where the
//! answer names it ([`MathNode::Arg`]). Layout, the OMML writer, the
//! reading a PDF gives as alt text and the maths editor work on those nodes
//! as on any others, so a component needs no code of its own in them; its
//! [`SpeechPiece`]s say the call in English and Polish where its nodes
//! alone would not say what it means.
//!
//! Numbers are given as literals (`9.81`, `12345.6`), never formatted:
//! layout writes them in the number format of the formula's text, with its
//! decimal marker and digit groups (SPEC §8.1).

use ecow::{EcoString, EcoVec, eco_format};

use crate::names::Name;
use crate::value::Value;

/// The most nodes, counted in every row, a function's answer may hold; an
/// answer with more is refused, as a formula of more nodes than the core
/// allows would be.
pub const MAX_MATH_NODES: usize = 10_000;

/// The deepest a function's answer may nest rows in rows.
pub const MAX_MATH_DEPTH: usize = 64;

/// A declaration of a maths function (SPEC §3.2, §8.4): its name, which a
/// formula calls unqualified where no other meaning and no other component
/// in use takes it, or qualified by the component's namespace; its
/// parameters; and what it makes, in a few words for an editor's menus.
#[derive(Debug, Clone, Eq, PartialEq, Hash)]
#[non_exhaustive]
pub struct MathFunctionDecl {
    /// The function's name: `qty`, `ce`.
    pub name: Name,
    /// Its parameters: the positional ones in order, then the named.
    pub params: EcoVec<MathParamDecl>,
    /// What it makes, in a few words: `a quantity with its unit`.
    pub description: EcoString,
}

impl MathFunctionDecl {
    /// A function of no parameters.
    pub fn new(name: Name) -> Self {
        Self {
            name,
            params: EcoVec::new(),
            description: EcoString::new(),
        }
    }

    /// The function with one more parameter.
    pub fn with_param(mut self, param: MathParamDecl) -> Self {
        self.params.push(param);
        self
    }

    /// The function, described for an editor's menus.
    pub fn with_description(mut self, description: impl Into<EcoString>) -> Self {
        self.description = description.into();
        self
    }

    /// The parameter called `name`.
    pub fn param(&self, name: &str) -> Option<&MathParamDecl> {
        self.params.iter().find(|p| p.name.as_str() == name)
    }

    /// The positional parameters, in order.
    pub fn positional(&self) -> impl Iterator<Item = &MathParamDecl> {
        self.params.iter().filter(|p| p.positional)
    }
}

/// A parameter of a maths function: its name, what it takes, whether it
/// is written by position or by name, and whether a call must give it.
#[derive(Debug, Clone, Eq, PartialEq, Hash)]
#[non_exhaustive]
pub struct MathParamDecl {
    /// Its name: `value`, `unit`, `digits`.
    pub name: Name,
    /// What it takes.
    pub kind: MathParamKind,
    /// Whether it is written by position (`qty(9.81, ..)`) rather than by
    /// name (`digits: 3`).
    pub positional: bool,
    /// Whether a call must give it.
    pub required: bool,
}

impl MathParamDecl {
    /// A positional parameter that a call must give.
    pub fn positional(name: Name, kind: MathParamKind) -> Self {
        Self {
            name,
            kind,
            positional: true,
            required: true,
        }
    }

    /// A named parameter that a call may leave out.
    pub fn named(name: Name, kind: MathParamKind) -> Self {
        Self {
            name,
            kind,
            positional: false,
            required: false,
        }
    }

    /// The parameter, which a call may leave out.
    pub fn optional(mut self) -> Self {
        self.required = false;
        self
    }
}

/// What a parameter of a maths function takes, which is also how an
/// editor edits it (SPEC §12.4): a maths argument is a slot of maths, a
/// number one word, and text the text between its quotes.
#[derive(Debug, Copy, Clone, Eq, PartialEq, Hash)]
#[non_exhaustive]
pub enum MathParamKind {
    /// A row of maths, which the answer places with [`MathNode::Arg`]: the
    /// species of `ce(..)`, a set's condition.
    Math,
    /// A number literal, as written: `9.81`, `-6.02e23`, `0.20e-6`; or a
    /// script's number placed with `#`.
    Number,
    /// Text in quotes: a unit, `"m s^-2"`; or a script's string.
    Text,
    /// A script's value: a number (`3`), a string (`"both"`), a name the
    /// script binds, or code placed with `#` (`#true`), as booleans are
    /// written in equations.
    Value,
}

/// The arguments of a call, by the names of the parameters given; a
/// parameter the call leaves out is not among them.
#[derive(Debug, Clone, Default, Eq, PartialEq, Hash)]
#[non_exhaustive]
pub struct MathArgs {
    /// The arguments, in the order of the declaration's parameters.
    pub args: EcoVec<(Name, MathArg)>,
}

impl MathArgs {
    /// No arguments.
    pub fn new() -> Self {
        Self::default()
    }

    /// The arguments with one more.
    pub fn with(mut self, name: Name, arg: MathArg) -> Self {
        self.args.push((name, arg));
        self
    }

    /// The argument of the parameter `name`, where the call gives it.
    pub fn get(&self, name: &str) -> Option<&MathArg> {
        self.args
            .iter()
            .find(|(n, _)| n.as_str() == name)
            .map(|(_, arg)| arg)
    }

    /// The number literal of the parameter `name`.
    pub fn number(&self, name: &str) -> Option<&str> {
        match self.get(name)? {
            MathArg::Number(literal) => Some(literal),
            _ => None,
        }
    }

    /// The text of the parameter `name`.
    pub fn text(&self, name: &str) -> Option<&str> {
        match self.get(name)? {
            MathArg::Text(text) => Some(text),
            _ => None,
        }
    }

    /// The value of the parameter `name`.
    pub fn value(&self, name: &str) -> Option<&Value> {
        match self.get(name)? {
            MathArg::Value(value) => Some(value),
            _ => None,
        }
    }
}

/// One argument of a call, as its parameter's kind reads it.
#[derive(Debug, Clone, Eq, PartialEq, Hash)]
#[non_exhaustive]
pub enum MathArg {
    /// A row of maths. The function does not see it: its answer places it
    /// with [`MathNode::Arg`], and speech says it with [`SpeechPiece::Arg`].
    Math,
    /// A number literal, as written: `-6.02e23`. Its digits, an optional
    /// point and more digits, an optional exponent; a minus sign before.
    Number(EcoString),
    /// Text.
    Text(EcoString),
    /// A value.
    Value(Value),
}

/// What a maths function answers: the nodes the formula holds in its
/// place, and what speech says for it.
#[derive(Debug, Clone, Eq, PartialEq, Hash)]
#[non_exhaustive]
pub struct MathOutput {
    /// The nodes, in the order they are set.
    pub nodes: EcoVec<MathNode>,
    /// What speech says for the call; its nodes are said as any others
    /// where it gives nothing.
    pub speech: Option<EcoVec<SpeechPiece>>,
    /// The call as plain text, for an output that sets a formula of the
    /// call alone as text (a quantity in a Word or PowerPoint run, D-969-1)
    /// and for text a dynamic element shows (SPEC §10.5); it stays a
    /// formula where this is `None`.
    pub plain: Option<EcoVec<TextPiece>>,
    /// Other forms of the answer, each shown where a keyword property of
    /// the component has another value at the formula: the solidus form
    /// of a unit where `units.unit-form` is `solidus` (D-1647-1). A call is
    /// answered before styles are known, so it answers every form at once
    /// and the core shows the one its formula's style chooses; the answer
    /// itself is the form of the property's initial value.
    pub forms: EcoVec<MathForm>,
}

/// Another form of a maths function's answer, which a formula whose
/// `property` (a keyword property the component declares) has the keyword
/// `value` shows instead of the answer ([`MathOutput::forms`]).
#[derive(Debug, Clone, Eq, PartialEq, Hash)]
#[non_exhaustive]
pub struct MathForm {
    /// The property, in the component's namespace: `unit-form`.
    pub property: Name,
    /// The keyword that shows this form: `solidus`.
    pub value: Name,
    /// The form: its nodes, speech and plain text. It has no forms of its
    /// own.
    pub output: MathOutput,
}

impl MathForm {
    /// The form `output`, shown where `property` is `value`.
    pub fn new(property: Name, value: Name, output: MathOutput) -> Self {
        Self {
            property,
            value,
            output,
        }
    }
}

impl MathOutput {
    /// An answer of these nodes.
    pub fn new(nodes: impl IntoIterator<Item = MathNode>) -> Self {
        Self {
            nodes: nodes.into_iter().collect(),
            speech: None,
            plain: None,
            forms: EcoVec::new(),
        }
    }

    /// The answer, with another form shown where the component's keyword
    /// property `property` is `value` ([`MathOutput::forms`]).
    pub fn with_form(mut self, property: Name, value: Name, output: MathOutput) -> Self {
        self.forms.push(MathForm::new(property, value, output));
        self
    }

    /// The answer, written so as plain text.
    pub fn with_plain(mut self, plain: impl IntoIterator<Item = TextPiece>) -> Self {
        self.plain = Some(plain.into_iter().collect());
        self
    }

    /// The answer, said so.
    pub fn with_speech(mut self, speech: impl IntoIterator<Item = SpeechPiece>) -> Self {
        self.speech = Some(speech.into_iter().collect());
        self
    }
}

/// A piece of what speech says for a call.
#[derive(Debug, Clone, Eq, PartialEq, Hash)]
#[non_exhaustive]
pub enum SpeechPiece {
    /// Words, in English and, where given, in Polish: `metres per second
    /// squared`. A function that says a unit after a number gives the
    /// form the number takes (`metre`, `metres`; `metra`, `metrów`).
    Words {
        /// The English words.
        english: EcoString,
        /// The Polish words; the English where not given.
        polish: Option<EcoString>,
    },
    /// A number literal, said in the formula's number format.
    Number(EcoString),
    /// A maths argument, said as its row.
    Arg(Name),
}

impl SpeechPiece {
    /// English words, said so in Polish too.
    pub fn words(english: impl Into<EcoString>) -> Self {
        Self::Words {
            english: english.into(),
            polish: None,
        }
    }

    /// Words in English and Polish.
    pub fn words_in(english: impl Into<EcoString>, polish: impl Into<EcoString>) -> Self {
        Self::Words {
            english: english.into(),
            polish: Some(polish.into()),
        }
    }
}

/// A piece of a call as plain text ([`MathOutput::plain`]).
#[derive(Debug, Clone, Eq, PartialEq, Hash)]
#[non_exhaustive]
pub enum TextPiece {
    /// Text as it is: `m`, `\u{a0}±\u{a0}`, its spaces no-break ones, so
    /// that the text does not break where the formula would not.
    Text(EcoString),
    /// A number's digits with an optional point and more digits, `9.81`,
    /// written in the number format of the text it stands in.
    Number(EcoString),
    /// A power, raised: digits and minus signs (`−2`), which an output
    /// that cannot raise text writes as superscript digits (`⁻²`).
    Raised(EcoString),
}

impl TextPiece {
    /// Text as it is.
    pub fn text(text: impl Into<EcoString>) -> Self {
        Self::Text(text.into())
    }

    /// An integer, raised.
    pub fn raised(n: i32) -> Self {
        let mut text = EcoString::new();
        if n < 0 {
            text.push(crate::decimal::MINUS);
        }
        text.push_str(&n.unsigned_abs().to_string());
        Self::Raised(text)
    }
}

/// A node a maths function answers: the nodes of the core's maths tree
/// that a component may make (SPEC §8.1), as plain data.
#[derive(Debug, Clone, Eq, PartialEq, Hash)]
#[non_exhaustive]
pub enum MathNode {
    /// A variable, set in italic: `x`.
    Ident(EcoString),
    /// A number's digits with an optional point and more digits, `9.81`,
    /// written in the formula's number format. A sign is a symbol before
    /// it and a power of ten its own nodes, as `× 10` with a superscript.
    Number(EcoString),
    /// A symbol: an operator, a relation, a unit's symbol (`kg`, set
    /// upright as one run with the class [`SymbolClass::Normal`]).
    Symbol {
        /// Its text: one character, or a unit's letters.
        text: EcoString,
        /// The class that spaces it; its character's own where `None`.
        class: Option<SymbolClass>,
    },
    /// Text set upright as words: `"if"`.
    Text(EcoString),
    /// A named operator set upright: `sin`.
    Operator(EcoString),
    /// A space of a fixed width.
    Space(MathSpace),
    /// The row of a maths argument, by its parameter's name.
    Arg(Name),
    /// A fraction.
    Frac {
        /// The numerator.
        num: EcoVec<MathNode>,
        /// The denominator.
        den: EcoVec<MathNode>,
    },
    /// A linear fraction, set on the line with a solidus between its
    /// parts: `m/s²` (D-1647-1).
    Slash {
        /// What stands before the solidus.
        num: EcoVec<MathNode>,
        /// What stands after it.
        den: EcoVec<MathNode>,
    },
    /// A base with scripts: `10^23`, a nuclide's `""_6^14 C`.
    Attach {
        /// The base.
        base: EcoVec<MathNode>,
        /// The subscript.
        sub: Option<EcoVec<MathNode>>,
        /// The superscript.
        sup: Option<EcoVec<MathNode>>,
        /// The subscript before the base.
        pre_sub: Option<EcoVec<MathNode>>,
        /// The superscript before the base.
        pre_sup: Option<EcoVec<MathNode>>,
    },
    /// A body with limits below and above it in every style: a reaction
    /// arrow with its conditions.
    Limits {
        /// The body.
        body: EcoVec<MathNode>,
        /// What stands below.
        below: Option<EcoVec<MathNode>>,
        /// What stands above.
        above: Option<EcoVec<MathNode>>,
    },
    /// A root.
    Root {
        /// The index; a square root where `None`.
        index: Option<EcoVec<MathNode>>,
        /// The radicand.
        radicand: EcoVec<MathNode>,
    },
    /// A body between delimiters that grow with it.
    Delimited {
        /// The opening delimiter, if any.
        open: Option<char>,
        /// The body.
        body: EcoVec<MathNode>,
        /// The closing delimiter, if any.
        close: Option<char>,
    },
    /// A body in another alphabet.
    Styled {
        /// The alphabet.
        alphabet: MathAlphabet,
        /// The body.
        body: EcoVec<MathNode>,
    },
}

impl MathNode {
    /// A symbol of its character's own class.
    pub fn symbol(text: impl Into<EcoString>) -> Self {
        Self::Symbol {
            text: text.into(),
            class: None,
        }
    }

    /// A symbol of a class.
    pub fn symbol_of(text: impl Into<EcoString>, class: SymbolClass) -> Self {
        Self::Symbol {
            text: text.into(),
            class: Some(class),
        }
    }

    /// The rows the node holds, in the order they are set.
    pub fn rows(&self) -> Vec<&EcoVec<MathNode>> {
        match self {
            Self::Ident(_)
            | Self::Number(_)
            | Self::Symbol { .. }
            | Self::Text(_)
            | Self::Operator(_)
            | Self::Space(_)
            | Self::Arg(_) => vec![],
            Self::Frac { num, den } | Self::Slash { num, den } => vec![num, den],
            Self::Attach {
                base,
                sub,
                sup,
                pre_sub,
                pre_sup,
            } => pre_sub
                .iter()
                .chain(pre_sup)
                .chain([base])
                .chain(sub)
                .chain(sup)
                .collect(),
            Self::Limits { body, below, above } => {
                [body].into_iter().chain(below).chain(above).collect()
            }
            Self::Root { index, radicand } => index.iter().chain([radicand]).collect(),
            Self::Delimited { body, .. } | Self::Styled { body, .. } => vec![body],
        }
    }
}

/// The class of a symbol, which decides the space around it (SPEC §8.2).
#[derive(Debug, Copy, Clone, Eq, PartialEq, Hash)]
#[non_exhaustive]
pub enum SymbolClass {
    /// An ordinary symbol: a unit, a digit.
    Normal,
    /// A binary operator: `+`, `×`.
    Binary,
    /// A relation: `=`, `→`.
    Relation,
    /// An opening delimiter.
    Opening,
    /// A closing delimiter.
    Closing,
    /// Punctuation: `,`.
    Punctuation,
    /// A large operator: `∑`.
    Large,
}

/// A space of a fixed width in a formula.
#[derive(Debug, Copy, Clone, Eq, PartialEq, Hash)]
#[non_exhaustive]
pub enum MathSpace {
    /// A thin space, ⅙ em: between a number and its unit.
    Thin,
    /// A medium space, ²⁄₉ em.
    Medium,
    /// A thick space, ⁵⁄₁₈ em.
    Thick,
    /// A quad, 1 em.
    Quad,
}

/// An alphabet of maths (SPEC §8.1).
#[derive(Debug, Copy, Clone, Eq, PartialEq, Hash)]
#[non_exhaustive]
pub enum MathAlphabet {
    /// Upright serif.
    Upright,
    /// Italic serif.
    Italic,
    /// Bold upright serif.
    Bold,
    /// Calligraphic.
    Calligraphic,
    /// Fraktur.
    Fraktur,
    /// Double-struck.
    DoubleStruck,
    /// Sans-serif.
    SansSerif,
    /// Monospace.
    Monospace,
}

/// Why a maths function refused a call: a message, the parameter whose
/// argument it is about, if any, and a hint.
#[derive(Debug, Clone, Eq, PartialEq, Hash)]
#[non_exhaustive]
pub struct MathError {
    /// What is wrong, as a sentence fragment: `unknown unit \`mx\``.
    pub message: EcoString,
    /// The parameter whose argument it is about; the core points at that
    /// argument, or at the call where it is none.
    pub param: Option<Name>,
    /// How to put it right.
    pub hint: Option<EcoString>,
    /// The bytes of a text argument's text it is about, where it is about
    /// part of it: the symbol of a unit the function cannot read.
    pub range: Option<std::ops::Range<usize>>,
}

impl MathError {
    /// An error about the call.
    pub fn new(message: impl Into<EcoString>) -> Self {
        Self {
            message: message.into(),
            param: None,
            hint: None,
            range: None,
        }
    }

    /// The error, about these bytes of its argument's text.
    pub fn in_range(mut self, range: std::ops::Range<usize>) -> Self {
        self.range = Some(range);
        self
    }

    /// The error, about the argument of `param`.
    pub fn at(mut self, param: Name) -> Self {
        self.param = Some(param);
        self
    }

    /// The error, with a hint.
    pub fn with_hint(mut self, hint: impl Into<EcoString>) -> Self {
        self.hint = Some(hint.into());
        self
    }
}

/// What is wrong with an answer: a node that the core cannot hold, an
/// argument the call does not take, too many nodes or too deep a nesting.
/// Empty where the answer is well formed.
pub fn check_output(decl: &MathFunctionDecl, output: &MathOutput) -> Vec<EcoString> {
    let mut problems = Vec::new();
    let mut count = 0;
    check_row(decl, &output.nodes, 1, &mut count, &mut problems);
    if count > MAX_MATH_NODES {
        problems.push(eco_format!(
            "{count} nodes, more than the {MAX_MATH_NODES} an answer may hold"
        ));
    }
    for piece in output.speech.iter().flatten() {
        match piece {
            SpeechPiece::Arg(name) => check_arg(decl, name, &mut problems),
            SpeechPiece::Number(literal) if !is_number_literal(literal) => problems.push(
                eco_format!("`{literal}` in its speech is not a number literal"),
            ),
            SpeechPiece::Words { english, .. } if english.trim().is_empty() => {
                problems.push("its speech has words that say nothing".into())
            }
            _ => {}
        }
    }
    for piece in output.plain.iter().flatten() {
        match piece {
            TextPiece::Number(literal)
                if !is_number_literal(literal) || literal.contains(['-', '+', 'e', 'E']) =>
            {
                problems.push(eco_format!(
                    "`{literal}` in its plain text is not the digits of a number"
                ))
            }
            TextPiece::Raised(text) if text.is_empty() => {
                problems.push("its plain text raises nothing".into())
            }
            _ => {}
        }
    }
    if output.forms.len() > MAX_MATH_FORMS {
        problems.push(eco_format!(
            "{} forms, more than the {MAX_MATH_FORMS} an answer may have",
            output.forms.len()
        ));
    }
    for form in &output.forms {
        if !form.output.forms.is_empty() {
            problems.push("a form that has forms of its own".into());
        }
        problems.extend(check_output(decl, &form.output));
    }
    problems.dedup();
    problems
}

/// The most forms an answer may have ([`MathOutput::forms`]).
pub const MAX_MATH_FORMS: usize = 8;

fn check_row(
    decl: &MathFunctionDecl,
    row: &[MathNode],
    depth: usize,
    count: &mut usize,
    problems: &mut Vec<EcoString>,
) {
    if depth > MAX_MATH_DEPTH {
        problems.push(eco_format!("rows nested deeper than {MAX_MATH_DEPTH}"));
        return;
    }
    for node in row {
        *count += 1;
        if *count > MAX_MATH_NODES {
            return;
        }
        match node {
            MathNode::Ident(text)
            | MathNode::Text(text)
            | MathNode::Operator(text)
            | MathNode::Symbol { text, .. }
                if text.is_empty() =>
            {
                problems.push("a node without text".into())
            }
            MathNode::Number(literal)
                if !is_number_literal(literal) || literal.contains(['-', '+', 'e', 'E']) =>
            {
                problems.push(eco_format!(
                    "`{literal}` is not a number literal (digits, a point and digits)"
                ))
            }
            MathNode::Arg(name) => check_arg(decl, name, problems),
            _ => {}
        }
        for row in node.rows() {
            check_row(decl, row, depth + 1, count, problems);
        }
    }
}

fn check_arg(decl: &MathFunctionDecl, name: &Name, problems: &mut Vec<EcoString>) {
    match decl.param(name.as_str()) {
        Some(param) if param.kind == MathParamKind::Math => {}
        Some(_) => problems.push(eco_format!(
            "it places `{name}`, which is not a maths parameter"
        )),
        None => problems.push(eco_format!(
            "it places `{name}`, which is no parameter of `{}`",
            decl.name
        )),
    }
}

/// Whether text is a number literal as [`MathArg::Number`] gives one:
/// an optional minus, digits, optionally a point and digits, optionally an
/// exponent (`e`, an optional sign, digits).
pub fn is_number_literal(text: &str) -> bool {
    let text = text.strip_prefix('-').unwrap_or(text);
    let (mantissa, exponent) = match text.split_once(['e', 'E']) {
        Some((m, e)) => (m, Some(e)),
        None => (text, None),
    };
    let digits = |s: &str| !s.is_empty() && s.bytes().all(|b| b.is_ascii_digit());
    let mantissa_ok = match mantissa.split_once('.') {
        Some((int, frac)) => digits(int) && digits(frac),
        None => digits(mantissa),
    };
    let exponent_ok = exponent.is_none_or(|e| digits(e.strip_prefix(['-', '+']).unwrap_or(e)));
    mantissa_ok && exponent_ok
}

#[cfg(test)]
mod tests {
    use super::*;

    fn name(s: &str) -> Name {
        Name::new(s).unwrap()
    }

    fn decl() -> MathFunctionDecl {
        MathFunctionDecl::new(name("ce"))
            .with_param(MathParamDecl::positional(
                name("species"),
                MathParamKind::Math,
            ))
            .with_param(MathParamDecl::named(name("charge"), MathParamKind::Number))
    }

    #[test]
    fn number_literals() {
        for ok in ["0", "9.81", "-6.02e23", "0.20e-6", "1E+3"] {
            assert!(is_number_literal(ok), "{ok}");
        }
        for bad in ["", ".5", "5.", "1e", "x", "1,5", "--1"] {
            assert!(!is_number_literal(bad), "{bad}");
        }
    }

    #[test]
    fn a_well_formed_answer_has_no_problems() {
        let output = MathOutput::new([
            MathNode::Arg(name("species")),
            MathNode::Space(MathSpace::Thin),
            MathNode::Attach {
                base: EcoVec::from([MathNode::Number("10".into())]),
                sub: None,
                sup: Some(EcoVec::from([MathNode::Number("3".into())])),
                pre_sub: None,
                pre_sup: None,
            },
        ])
        .with_speech([
            SpeechPiece::Arg(name("species")),
            SpeechPiece::words("ions"),
        ]);
        assert_eq!(check_output(&decl(), &output), Vec::<EcoString>::new());
    }

    #[test]
    fn an_answer_names_only_maths_parameters() {
        let output = MathOutput::new([
            MathNode::Arg(name("charge")),
            MathNode::Arg(name("other")),
            MathNode::Number("1,5".into()),
            MathNode::Ident("".into()),
        ]);
        let problems = check_output(&decl(), &output);
        assert_eq!(problems.len(), 4, "{problems:?}");
    }
}
