//! Office Math (OMML) from Folio's math tree (SPEC §8.3).
//!
//! A [`Math`] is written element by element from its [`Formula`], as the
//! table in [`folio_math`]'s documentation maps each node, so that Word's
//! and PowerPoint's equation editors can edit it: an inline formula as an
//! `m:oMath`, a display as an `m:oMathPara` of one `m:oMath`, its lines,
//! where it has several, the rows of one `m:eqArr`, with the equation
//! numbers of its lines after `#` in those rows ([`write_numbered`],
//! [`write_display_numbered`]), as Word writes numbered equations: Word
//! sets an `m:oMath` that shares its
//! paragraph with text inline, so a number outside it would make a
//! display inline (#1071). The runs' formatting beyond the
//! math (their font and size) is the host's: `w:rPr` in a Word document,
//! `a:rPr` in a slide, written by the closure the caller passes.
//!
//! The writer is deterministic: it walks the tree in order and keeps no
//! map. A formula larger than [`MAX_NODES`] nodes or deeper than
//! [`MAX_DEPTH`], as a script can build from shared parts, is not written
//! ([`fits`]): the caller writes its fallback instead.

use folio_math::layout::{VectorStyle, office_row};
use folio_math::{
    Attach, CancelStroke, ColumnAlign, DecorationKind, Formula, MathClass, MathVariant, Node,
    NumberFormat, Row,
};

use crate::provenance::ProvenanceId;
use crate::xml::XmlWriter;

/// The OMML namespace (`m:`).
pub const NAMESPACE: &str = "http://schemas.openxmlformats.org/officeDocument/2006/math";

/// The most nodes a formula written as OMML has, counting shared rows as
/// often as they occur ([`Row::size`]).
pub const MAX_NODES: u64 = 20_000;

/// The space between the parts of a case, an em, as layout sets it: three
/// of a third, as PowerPoint sets the rows further apart around an em space.
const CASES_SPACE: &str = "\u{2004}\u{2004}\u{2004}";

/// The deepest a formula written as OMML nests ([`Formula::depth`]).
pub const MAX_DEPTH: u32 = 128;

/// A formula to write as OMML.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct Math {
    /// The formula.
    pub formula: Formula,
    /// How its numbers are written: the language's decimal marker and
    /// digit groups (SPEC §8.1).
    pub number: NumberFormat,
    /// How its vectors are set: `math.vector`'s `math-style`.
    pub vector: VectorStyle,
    /// Whether it is bold, as a whole (SPEC §8.2, D-2056-1): its runs in
    /// the math's bold styles, a variable's letters in bold italic. The
    /// signs that are properties of an element, such as a large operator's
    /// and brackets, and equation numbers stay regular.
    pub bold: bool,
    /// Only this line, without its alignment points, or the whole formula.
    pub line: Option<usize>,
    /// Whether it is set as a display: limits of n-ary operators below and
    /// above them, as layout sets them.
    pub display: bool,
    /// How an inline formula in display style is enlarged, or `None` for
    /// one in text style. Read only where [`display`](Self::display) is
    /// off: a display has its size from the application.
    pub enlarge: Option<Enlarge>,
    /// Whether quoted text that stands smaller than the formula's own, in
    /// scripts and in the fractions of an inline formula, is written as
    /// upright letters of the math, for PowerPoint: it sets normal text
    /// (`m:nor`) at the size its run says, whatever it stands in, where
    /// Word makes it smaller (D-1982-1).
    pub upright_text: bool,
    /// Whether it is a paragraph of its own (`m:oMathPara`), or stands in
    /// a paragraph's line (`m:oMath`).
    pub paragraph: bool,
    /// Where it comes from (SPEC §6.4).
    pub provenance: ProvenanceId,
}

/// How an inline formula in display style is written at a display's size
/// (SPEC §8.3, D-1333-3): Word and PowerPoint set every inline `m:oMath`
/// in text style, each with its own way around it, as measured in both
/// (#1333).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Enlarge {
    /// Word: the parts of a fraction and the signs of large operators in
    /// larger type ([`RunSize`]), as it ignores `m:argSz`. The number is
    /// the size of the formula's text, in half-points, which they are
    /// larger than.
    Word(u32),
    /// PowerPoint: the parts of a fraction one argument size larger
    /// (`m:argSz`), and the signs of large operators in larger type.
    PowerPoint,
}

/// The size of the type a run or a sign is written in, against the text
/// of its formula.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default)]
pub enum RunSize {
    /// The text's own size.
    #[default]
    Text,
    /// What Word shrinks back to the text's size in the parts of an
    /// inline fraction: 1.4 times the text.
    Part,
    /// What it shrinks to the size of any script in the scripts of those
    /// parts, which it shrinks more: 1.23 times the text.
    Script,
    /// A large operator's sign as tall as a display's: twice the text.
    Sign,
}

impl RunSize {
    /// The size for text of the size `text`, in the same unit, rounded.
    pub fn of(self, text: u32) -> u32 {
        match self {
            Self::Text => text,
            Self::Part => (text.saturating_mul(7).saturating_add(2)) / 5,
            Self::Script => (text.saturating_mul(123).saturating_add(50)) / 100,
            Self::Sign => text.saturating_mul(2),
        }
    }
}

/// A tab to a place of the text's width, whatever the paragraph's tab
/// stops, Word's `w:ptab`, or to the paragraph's next stop
/// ([`Inline::PositionTab`](crate::docx::Inline::PositionTab)). A DOCX
/// numbered display is not set by them: a formula that shares its
/// paragraph with tabs and text is inline in Word, so its number goes
/// after a `#` in its row ([`write_display_numbered`], #1071).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum PositionTab {
    /// To the middle of the text's width: what follows is centred there.
    Center,
    /// To the end of the text's width: what follows ends there.
    End,
    /// To the paragraph's next tab stop, which may stand past the text's
    /// width: Word ends a `w:ptab` at the margin even where the paragraph
    /// reaches past it (D-2051-2).
    Stop,
}

impl PositionTab {
    /// Writes the tab, in a run of its own.
    pub(crate) fn write(self, w: &mut XmlWriter) {
        w.start("w:r", &[]);
        let alignment = match self {
            Self::Center => "center",
            Self::End => "right",
            Self::Stop => {
                w.empty("w:tab", &[]);
                w.end("w:r");
                return;
            }
        };
        w.empty(
            "w:ptab",
            &[
                ("w:relativeTo", "margin"),
                ("w:alignment", alignment),
                ("w:leader", "none"),
            ],
        );
        w.end("w:r");
    }
}

/// How a math run looks beyond what OMML says of it, for the host's run
/// properties: whether it is set in italic and in bold, and in which size.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default)]
pub struct RunLook {
    /// Italic.
    pub italic: bool,
    /// Bold.
    pub bold: bool,
    /// Its size against the formula's text.
    pub size: RunSize,
}

/// Whether a formula can be written as OMML: no more than [`MAX_NODES`]
/// nodes and [`MAX_DEPTH`] deep.
pub fn fits(formula: &Formula) -> bool {
    let size = formula
        .lines()
        .iter()
        .fold(0u64, |size, line| size.saturating_add(line.row.size()));
    size <= MAX_NODES && formula.depth() <= MAX_DEPTH
}

/// Whether a formula is higher than a line of the text around it: it has
/// parts over one another, such as a stacked fraction, or symbols that
/// grow, such as a root's or a sum's. Scripts, but for those of a relation,
/// which stand over and under it, accents and what stands in a row are not.
pub fn tall(formula: &Formula) -> bool {
    fn grows(node: &Node) -> bool {
        match node {
            Node::Frac(frac) => !frac.linear || node.rows().into_iter().any(high),
            Node::Binom(_)
            | Node::Nary(_)
            | Node::Root(_)
            | Node::Matrix(_)
            | Node::Cases(_)
            | Node::Decoration(_)
            | Node::Boxed(_)
            | Node::Limits(_) => true,
            Node::Attach(attach) if attach.sub.is_some() || attach.sup.is_some() => {
                let relation =
                    |n: &Node| matches!(n, Node::Symbol(a) if a.class == MathClass::Relation);
                attach.base.single().is_some_and(relation) || node.rows().into_iter().any(high)
            }
            _ => node.rows().into_iter().any(high),
        }
    }
    fn high(row: &Row) -> bool {
        row.nodes().iter().any(grows)
    }
    let lines = formula.lines();
    lines.len() > 1 || lines.iter().any(|line| high(&line.row))
}

/// What makes a line higher than text, from the least that counts.
#[derive(Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
enum High {
    /// A root of what is of text's height.
    Root,
    Stacked,
    /// A matrix or cases, in rows of text's height.
    Rows,
    Integral,
    /// A root of anything higher.
    TallRoot,
    /// A sum, with whether it has a limit below.
    Sum(bool),
}

/// The highest thing in each of a formula's lines, `None` in one of text's
/// height.
fn highest(formula: &Formula) -> Vec<Option<High>> {
    fn of(row: &Row) -> Option<High> {
        row.nodes().iter().filter_map(node).max()
    }
    fn node(node: &Node) -> Option<High> {
        match node {
            Node::Root(root) => Some(match of(&root.radicand) {
                None => High::Root,
                Some(_) => High::TallRoot,
            }),
            Node::Nary(nary) if folio_math::is_integral(nary.op) => Some(High::Integral),
            Node::Nary(nary) => Some(High::Sum(nary.sub.is_some())),
            Node::Frac(frac) if !frac.linear => Some(High::Stacked),
            Node::Matrix(_) | Node::Cases(_)
                if node.rows().into_iter().all(|row| of(row).is_none()) =>
            {
                Some(High::Rows)
            }
            Node::Binom(_)
            | Node::Matrix(_)
            | Node::Cases(_)
            | Node::Decoration(_)
            | Node::Boxed(_)
            | Node::Limits(_) => Some(High::Stacked),
            // A script is not of the line's height, but a limit is over or
            // under it.
            Node::Attach(attach) if attach.sub.is_some() || attach.sup.is_some() => {
                let limits = |n: &Node| match n {
                    Node::Symbol(atom) => atom.class == MathClass::Relation,
                    Node::Operator(operator) => operator.limits,
                    _ => false,
                };
                match attach.base.single().is_some_and(limits) {
                    true => Some(High::Stacked),
                    false => of(&attach.base),
                }
            }
            _ => node.rows().into_iter().filter_map(of).max(),
        }
    }
    (formula.lines().iter()).map(|line| of(&line.row)).collect()
}

/// How a display formula goes up in its line in Word where that is a multiple
/// below single spacing, by the highest thing in it: the share it goes up by
/// of what the multiple takes off the line. `None` for one line of text's
/// height, which goes up most. Where its lines are `split` into paragraphs,
/// this is its first one. A sum with its limits does not go up. Measured in
/// Word (#1993); what is not is taken to go up as fractions do. A table's cell
/// cuts off what the line has no room for then, below as above (#2057).
pub fn lift(formula: &Formula, split: bool) -> Option<f64> {
    let mut lines = highest(formula);
    if split {
        lines.truncate(1);
    }
    let high = lines.iter().copied().flatten().max();
    // Several lines are one array, which goes up as a fraction does.
    if high.is_none() && lines.len() < 2 {
        return None;
    }
    Some(match high {
        Some(High::Sum(_)) => 0.0,
        Some(High::Integral) => 0.18,
        Some(High::TallRoot) => 0.3,
        Some(High::Root) if lines.len() < 2 => 0.77,
        None | Some(High::Root | High::Rows | High::Stacked) => 0.44,
    })
}

/// How much further a display formula reaches above its first baseline and
/// below its last in Word than in Folio, as shares of its font size, by the
/// highest thing in those lines: Word's math font is always its own, and sets
/// the limits of a sum and the bar of a root further out, but its integrals
/// and the brackets of a matrix less far. `None` where all its lines are of
/// text's height. Measured in Word (#1941), a stacked fraction's as the mean of
/// low and high ones, and a matrix's and cases' with two rows of text's height;
/// the rest are taken to reach as fractions do.
pub fn past(formula: &Formula) -> Option<(f64, f64)> {
    const LIMITS: (f64, f64) = (0.455, 0.2);
    const FRACTION: (f64, f64) = (0.24, 0.02);
    const ROOT: (f64, f64) = (0.125, 0.075);
    const TALL_ROOT: (f64, f64) = (0.29, 0.235);
    const INTEGRAL: (f64, f64) = (0.0, 0.0);
    const ROWS: (f64, f64) = (-0.15, -0.25);
    let lines = highest(formula);
    if lines.iter().all(Option::is_none) {
        return None;
    }
    let share = |line: Option<&Option<High>>| match line.copied().flatten() {
        None => (0.0, 0.0),
        Some(High::Root) => ROOT,
        Some(High::Stacked) => FRACTION,
        Some(High::TallRoot) => TALL_ROOT,
        Some(High::Rows) => ROWS,
        Some(High::Integral) => INTEGRAL,
        Some(High::Sum(true)) => LIMITS,
        // Its sign alone reaches as far up as with a limit there (measured
        // with one below).
        Some(High::Sum(false)) => (LIMITS.0, FRACTION.1),
    };
    let mut above = share(lines.first()).0;
    if formula.lines().first().is_some_and(|line| deep(&line.row)) {
        above = above.max(DEEP);
    }
    Some((above, share(lines.last()).1))
}

/// How much further than in Folio a display formula reaches above its baseline
/// in Word, as a share of its font size, where a fraction in it is [`deep`]:
/// Word sets each level at the size of the first one, and Folio smaller
/// (measured, #2057).
const DEEP: f64 = 0.54;

/// Whether a fraction in `row` has another in its numerator whose own holds a
/// third, or a root of a fraction there.
fn deep(row: &Row) -> bool {
    /// How many fractions stand over one another in it, a root of one as two.
    fn levels(row: &Row) -> usize {
        let level = |node: &Node| match node {
            Node::Frac(frac) if !frac.linear => 1 + levels(&frac.num),
            Node::Root(root) => match levels(&root.radicand) {
                0 => 0,
                inner => inner + 1,
            },
            _ => node.rows().into_iter().map(levels).max().unwrap_or(0),
        };
        row.nodes().iter().map(level).max().unwrap_or(0)
    }
    row.nodes().iter().any(|node| match node {
        Node::Frac(frac) if !frac.linear => levels(&frac.num) > 1,
        // Nothing below the baseline or beside the line counts.
        Node::Attach(attach) => deep(&attach.base),
        Node::Nary(_) | Node::Matrix(_) | Node::Cases(_) | Node::Binom(_) => false,
        node => node.rows().into_iter().any(deep),
    })
}

/// Whether a formula's lines align: it has several and alignment points
/// in them, the `&` of an `m:eqArr`'s rows.
pub fn aligned(formula: &Formula) -> bool {
    let lines = formula.lines();
    lines.len() > 1
        && lines.iter().any(|line| {
            line.row
                .nodes()
                .iter()
                .any(|n| matches!(n, Node::AlignPoint(_)))
        })
}

/// Writes a formula as OMML, each run's host properties by `props`, and
/// returns the text of its runs, in order, as a reader sees it, for the
/// provenance log. A formula that does not [`fit`](fits) writes nothing
/// and returns `None`.
pub fn write(
    w: &mut XmlWriter,
    math: &Math,
    props: &dyn Fn(&mut XmlWriter, RunLook),
) -> Option<String> {
    write_numbered(w, math, &[], props)
}

/// A line's equation number in a numbered equation array
/// ([`write_numbered`]): its text, and the bookmark around it, if any:
/// its id, unique in the document, and its name; or, where it has
/// [`parts`](Self::parts), those in its place.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct LineNumber {
    /// The number as Folio shows it (`(2)`).
    pub text: String,
    /// The bookmark that a reference to the line names.
    pub bookmark: Option<(u32, String)>,
    /// What the number is written as, where it is more than its text: its
    /// value a field, bookmarks among its pieces. Where it has parts, they
    /// are written in place of `text` and `bookmark`.
    pub parts: Vec<NumberPart>,
    /// Whether it numbers the whole formula, or the line of one it is
    /// ([`Math::line`]), not its first line: as the only number of
    /// [`write_numbered`], it is set beside all its lines
    /// ([`write_display_numbered`], #1071).
    pub whole: bool,
    /// The spaces after it ([`spaces`]), which keep it off the margin: Word
    /// heeds no indent of an equation's paragraph for its number (measured,
    /// #1767).
    pub after: String,
}

impl LineNumber {
    /// A number without a bookmark.
    pub fn new(text: impl Into<String>) -> Self {
        Self {
            text: text.into(),
            bookmark: None,
            parts: Vec::new(),
            whole: false,
            after: String::new(),
        }
    }

    /// The number of a whole formula, written as `parts`, its text
    /// theirs.
    pub fn whole(parts: Vec<NumberPart>) -> Self {
        let text = parts
            .iter()
            .filter_map(|part| match part {
                NumberPart::Text(text) | NumberPart::Field { result: text, .. } => {
                    Some(text.as_str())
                }
                NumberPart::BookmarkStart { .. } | NumberPart::BookmarkEnd { .. } => None,
            })
            .collect();
        Self {
            text,
            bookmark: None,
            parts,
            whole: true,
            after: String::new(),
        }
    }
}

/// Spaces of Word's math font as wide as `ems`, to the nearest that em
/// spaces and no-break spaces, 0.22 em wide, make.
pub fn spaces(ems: f64) -> String {
    const NARROW: f64 = 0.22;
    let whole = ems.max(0.0).floor();
    let rest = ((ems.max(0.0) - whole) / NARROW).round();
    // As many as the widest page is wide.
    let whole = "\u{2003}".repeat(whole.min(1440.0) as usize);
    whole + &"\u{a0}".repeat(rest as usize)
}

/// A piece of an equation number in its row ([`LineNumber::parts`]), as
/// OMML holds it among its runs.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub enum NumberPart {
    /// Text, a run of normal text (`m:nor`).
    Text(String),
    /// A field around its result, a run of normal text: a complex field
    /// whose characters and instruction are math runs (`m:r`), as OMML's
    /// runs hold a run's content.
    Field {
        /// Its instruction, without the spaces Word puts around it
        /// (`SEQ Equation \* ARABIC`).
        instruction: String,
        /// Its result as Folio computed it.
        result: String,
    },
    /// A bookmark's start: its id, unique in the document, and its name.
    BookmarkStart {
        /// The id.
        id: u32,
        /// The name.
        name: String,
    },
    /// A bookmark's end.
    BookmarkEnd {
        /// The id of its start.
        id: u32,
    },
}

/// Writes a formula as OMML as [`write`](write()) does, and where it is a
/// whole display in a paragraph of its own with an equation number for
/// any of its lines in `numbers` (by line), the lines as one `m:eqArr`
/// that keeps their alignment points, each number in its line's row
/// after a `#` (`m:maxDist` on), which Word sets flush right at the
/// margin (#1025). A number is normal text (`m:nor`), with a bookmark it
/// has around it in the row, or its [`parts`](LineNumber::parts).
/// `numbers` is read only for a whole formula (no `line`) in a paragraph
/// of its own, or, where it is one number of the
/// [`whole`](LineNumber::whole) formula, for a formula or line in a
/// paragraph of its own, then written as [`write_display_numbered`]
/// writes it.
pub fn write_numbered(
    w: &mut XmlWriter,
    math: &Math,
    numbers: &[Option<LineNumber>],
    props: &dyn Fn(&mut XmlWriter, RunLook),
) -> Option<String> {
    if let [Some(number)] = numbers
        && number.whole
        && math.paragraph
    {
        return write_display_numbered(w, math, number, props);
    }
    if !fits(&math.formula) {
        return None;
    }
    let mut writer = Writer {
        w,
        props,
        number: math.number,
        vector: math.vector,
        bold: math.bold,
        display: math.display,
        enlarge: math.enlarge.filter(|_| !math.display),
        level: match math.enlarge {
            Some(_) if !math.display => Level::Display,
            _ => Level::Text,
        },
        style: Style::default(),
        script: false,
        fraction: false,
        upright_text: math.upright_text,
        cases: false,
        array: false,
        pending: None,
        text: String::new(),
    };
    let lines = math.formula.lines();
    let one = |i: usize| lines.get(i).map(|line| &line.row);
    let aligned = aligned(&math.formula);
    if math.paragraph {
        writer.w.start("m:oMathPara", &[("xmlns:m", NAMESPACE)]);
        writer.w.start("m:oMathParaPr", &[]);
        writer.w.empty("m:jc", &[("m:val", "centerGroup")]);
        writer.w.end("m:oMathParaPr");
        let numbered = math.line.is_none() && numbers.iter().any(Option::is_some);
        match math.line {
            Some(i) => writer.math(one(i), false),
            None if numbered => {
                writer.w.start("m:oMath", &[]);
                writer.eq_arr(lines.iter().map(|l| &l.row), aligned, numbers);
                writer.w.end("m:oMath");
            }
            // Several lines are one array, whose rows are centred where
            // nothing aligns them: Word and PowerPoint set an `m:oMath` of
            // each on one line (#1973).
            None if lines.len() > 1 => writer.lines(lines.iter().map(|l| &l.row), aligned),
            None => writer.math(one(0), false),
        }
        writer.w.end("m:oMathPara");
    } else {
        writer.w.start("m:oMath", &[("xmlns:m", NAMESPACE)]);
        match math.line {
            Some(i) => writer.row(one(i).cloned().unwrap_or_default().nodes(), false),
            None if lines.len() > 1 => {
                writer.eq_arr(lines.iter().map(|l| &l.row), aligned, &[]);
            }
            None => writer.row(one(0).cloned().unwrap_or_default().nodes(), false),
        }
        writer.flush();
        writer.w.end("m:oMath");
    }
    Some(writer.text)
}

/// Writes a display, or the line of one it is ([`Math::line`]), numbered
/// as a whole, as Word numbers an equation (#1071): one `m:oMathPara`,
/// to stand alone in its paragraph, as Word sets an `m:oMath` that shares
/// its paragraph with text inline, whose `m:oMath` is one `m:eqArr` of
/// one row (`m:maxDist` on): the formula, then a `#` and `number`, which
/// Word sets flush right at the margin. The formula's lines, where it
/// has several, are an `m:eqArr` of their own in that row, keeping their
/// alignment points, so that the number stands beside them all. Returns
/// the text of its runs as [`write`](write()) does.
pub fn write_display_numbered(
    w: &mut XmlWriter,
    math: &Math,
    number: &LineNumber,
    props: &dyn Fn(&mut XmlWriter, RunLook),
) -> Option<String> {
    if !fits(&math.formula) {
        return None;
    }
    let mut writer = Writer {
        w,
        props,
        number: math.number,
        vector: math.vector,
        bold: math.bold,
        display: math.display,
        enlarge: math.enlarge.filter(|_| !math.display),
        level: match math.enlarge {
            Some(_) if !math.display => Level::Display,
            _ => Level::Text,
        },
        style: Style::default(),
        script: false,
        fraction: false,
        upright_text: math.upright_text,
        cases: false,
        array: true,
        pending: None,
        text: String::new(),
    };
    let lines = math.formula.lines();
    writer.w.start("m:oMathPara", &[("xmlns:m", NAMESPACE)]);
    writer.w.start("m:oMathParaPr", &[]);
    writer.w.empty("m:jc", &[("m:val", "centerGroup")]);
    writer.w.end("m:oMathParaPr");
    writer.w.start("m:oMath", &[]);
    writer.w.start("m:eqArr", &[]);
    writer.w.start("m:eqArrPr", &[]);
    writer.w.empty("m:maxDist", &[("m:val", "1")]);
    writer.w.end("m:eqArrPr");
    writer.w.start("m:e", &[]);
    match math.line {
        Some(i) => {
            if let Some(line) = lines.get(i) {
                writer.row(line.row.nodes(), false);
            }
        }
        None if lines.len() > 1 => {
            writer.eq_arr(lines.iter().map(|l| &l.row), aligned(&math.formula), &[]);
        }
        None => {
            if let Some(line) = lines.first() {
                writer.row(line.row.nodes(), false);
            }
        }
    }
    writer.line_number(number);
    writer.w.end("m:e");
    writer.w.end("m:eqArr");
    writer.w.end("m:oMath");
    writer.w.end("m:oMathPara");
    Some(writer.text)
}

/// The text of a formula's runs as [`write`](write()) writes them, in order, as a
/// reader of the file sees it; `None` where it does not [`fit`](fits).
pub fn text(math: &Math) -> Option<String> {
    write(&mut XmlWriter::new(), math, &|_, _| {})
}

/// The `m:sty` of a run.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Sty {
    Plain,
    Bold,
    Italic,
    BoldItalic,
}

impl Sty {
    fn val(self) -> &'static str {
        match self {
            Self::Plain => "p",
            Self::Bold => "b",
            Self::Italic => "i",
            Self::BoldItalic => "bi",
        }
    }
}

/// The alphabet the runs written now are in, as [`Node::Styled`] and
/// vectors set it.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
struct Style {
    sty: Option<Sty>,
    scr: Option<&'static str>,
}

/// A run's OMML properties.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct RunProps {
    sty: Option<Sty>,
    scr: Option<&'static str>,
    /// In an `m:box`: an `&` or a `#` to show, which an `m:eqArr` would
    /// read as a mark of its own. Word leaves out a literal one (`m:lit`).
    boxed: bool,
    /// Normal text (`m:nor`): quoted text.
    nor: bool,
    /// Whether the math italicises it by default: a letter of a variable.
    letter: bool,
}

impl RunProps {
    /// Whether the math italicises the run where no style is written: a
    /// variable's letters in no other alphabet.
    fn italic(self) -> bool {
        self.letter && !self.nor && self.scr.is_none()
    }

    /// Its style in a bold formula: the bold form of the one it has.
    fn bolder(self) -> Sty {
        match self.sty {
            Some(Sty::Italic | Sty::BoldItalic) => Sty::BoldItalic,
            None if self.italic() => Sty::BoldItalic,
            Some(Sty::Plain | Sty::Bold) | None => Sty::Bold,
        }
    }
}

/// What the nodes written now are part of, in an inline formula that is
/// enlarged ([`Math::enlarge`]).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Level {
    /// The formula itself, set as a display's: fractions and large
    /// operators here are enlarged.
    Display,
    /// A part of an enlarged fraction, at the size of the text: fractions
    /// and cells inside it stay small, as in a display.
    Part,
    /// A script or limit in such a part.
    Script,
    /// At the size the application gives it: all of a formula that is not
    /// enlarged, and scripts, cells and inner fractions of one that is.
    Text,
}

impl Level {
    /// The level of a fraction's parts.
    fn part(self) -> Self {
        match self {
            Self::Display => Self::Part,
            _ => Self::Text,
        }
    }

    /// The level of scripts and limits, which the application shrinks by
    /// itself.
    fn script(self) -> Self {
        match self {
            Self::Part => Self::Script,
            _ => Self::Text,
        }
    }
}

struct Writer<'a, 'w> {
    w: &'w mut XmlWriter,
    props: &'a dyn Fn(&mut XmlWriter, RunLook),
    number: NumberFormat,
    vector: VectorStyle,
    /// Whether the runs written now are bold ([`Math::bold`]).
    bold: bool,
    display: bool,
    enlarge: Option<Enlarge>,
    level: Level,
    style: Style,
    /// Whether the nodes written now are in a script or a limit.
    script: bool,
    /// Whether the nodes written now are in a fraction.
    fraction: bool,
    /// [`Math::upright_text`].
    upright_text: bool,
    /// Whether the rows of an array written now are cases, whose parts each
    /// start at one place. An array sets what is before an odd `&` flush
    /// right at it and what follows flush left, so each part starts with one,
    /// and an even one ends it.
    cases: bool,
    /// Whether the nodes written now are in an `m:eqArr`.
    array: bool,
    /// A run not yet written, joined with the next of the same properties.
    pending: Option<(RunProps, String)>,
    text: String,
}

impl Writer<'_, '_> {
    /// Writes with `body` at a level.
    fn at(&mut self, level: Level, body: impl FnOnce(&mut Self)) {
        self.flush();
        let saved = std::mem::replace(&mut self.level, level);
        body(self);
        self.flush();
        self.level = saved;
    }

    /// The size of the runs written now.
    fn size(&self) -> RunSize {
        match (self.enlarge, self.level) {
            (Some(Enlarge::Word(_)), Level::Part) => RunSize::Part,
            (Some(Enlarge::Word(_)), Level::Script) => RunSize::Script,
            _ => RunSize::Text,
        }
    }

    /// The parts of a fraction or a binomial, its numerator and its
    /// denominator, enlarged where it is set as a display's (SPEC §8.3).
    fn parts(&mut self, num: &Row, den: &Row) {
        let larger = self.enlarge == Some(Enlarge::PowerPoint) && self.level == Level::Display;
        let saved = std::mem::replace(&mut self.fraction, true);
        self.at(self.level.part(), |this| {
            for (name, row) in [("m:num", num), ("m:den", den)] {
                if row.nodes().is_empty() {
                    this.w.empty(name, &[]);
                    continue;
                }
                this.w.start(name, &[]);
                if larger {
                    this.w.start("m:argPr", &[]);
                    this.w.empty("m:argSz", &[("m:val", "1")]);
                    this.w.end("m:argPr");
                }
                this.row(row.nodes(), false);
                this.flush();
                this.w.end(name);
            }
        });
        self.fraction = saved;
    }

    /// One `m:oMath` of a row.
    fn math(&mut self, row: Option<&Row>, align: bool) {
        self.w.start("m:oMath", &[]);
        if let Some(row) = row {
            self.row(row.nodes(), align);
        }
        self.flush();
        self.w.end("m:oMath");
    }

    /// One `m:oMath` of an equation array of lines.
    fn lines<'r>(&mut self, rows: impl Iterator<Item = &'r Row>, align: bool) {
        self.w.start("m:oMath", &[]);
        self.eq_arr(rows, align, &[]);
        self.w.end("m:oMath");
    }

    /// An `m:eqArr` of rows, their alignment points `&` where `align`, and
    /// the equation number each has in `numbers` after a `#` at its end.
    fn eq_arr<'r>(
        &mut self,
        rows: impl Iterator<Item = &'r Row>,
        align: bool,
        numbers: &[Option<LineNumber>],
    ) {
        self.flush();
        let saved = std::mem::replace(&mut self.array, true);
        self.w.start("m:eqArr", &[]);
        if numbers.iter().any(Option::is_some) {
            // The distance to the number as Word sets it: the most the
            // line allows.
            self.w.start("m:eqArrPr", &[]);
            self.w.empty("m:maxDist", &[("m:val", "1")]);
            self.w.end("m:eqArrPr");
        }
        for (i, row) in rows.enumerate() {
            match numbers.get(i).and_then(Option::as_ref) {
                Some(number) => {
                    self.w.start("m:e", &[]);
                    self.row(row.nodes(), align);
                    self.line_number(number);
                    self.w.end("m:e");
                }
                None => {
                    self.w.start("m:e", &[]);
                    if self.cases {
                        self.atom("&", Kind::Mark);
                    }
                    self.row(row.nodes(), align);
                    self.flush();
                    self.w.end("m:e");
                }
            }
        }
        self.w.end("m:eqArr");
        self.array = saved;
    }

    /// A `#` and an equation number after it, at the end of an
    /// `m:eqArr`'s row, each a run of its own, the number normal text, so
    /// that its spaces and punctuation stay as its pattern writes them.
    /// It is regular beside a bold formula too (D-2056-1).
    fn line_number(&mut self, number: &LineNumber) {
        self.flush();
        let bold = std::mem::replace(&mut self.bold, false);
        self.atom("#", Kind::Mark);
        self.flush();
        if number.parts.is_empty() {
            // Its bookmark around it: OMML holds bookmarks among its runs
            // (#1040).
            if let Some((id, name)) = &number.bookmark {
                self.bookmark_start(*id, name);
            }
            self.atom(&number.text, Kind::Text);
            self.flush();
            if let Some((id, _)) = &number.bookmark {
                self.bookmark_end(*id);
            }
        }
        for part in &number.parts {
            match part {
                NumberPart::Text(text) => {
                    self.atom(text, Kind::Text);
                    self.flush();
                }
                NumberPart::Field {
                    instruction,
                    result,
                } => {
                    // A complex field of math runs, as an `m:r` holds a
                    // run's content: its begin, instruction, separator,
                    // result and end.
                    self.field_char("begin");
                    self.field_run(|w| {
                        w.text_element(
                            "w:instrText",
                            &[("xml:space", "preserve")],
                            &format!(" {} ", instruction.trim()),
                        );
                    });
                    self.field_char("separate");
                    self.atom(result, Kind::Text);
                    self.flush();
                    self.field_char("end");
                }
                NumberPart::BookmarkStart { id, name } => self.bookmark_start(*id, name),
                NumberPart::BookmarkEnd { id } => self.bookmark_end(*id),
            }
        }
        if !number.after.is_empty() {
            self.atom(&number.after, Kind::Text);
            self.flush();
        }
        self.bold = bold;
    }

    /// A run of a field's character (`w:fldChar`) among the runs.
    fn field_char(&mut self, kind: &str) {
        self.field_run(|w| w.empty("w:fldChar", &[("w:fldCharType", kind)]));
    }

    /// A run of normal text that holds `content` in place of its text: a
    /// field's character or instruction.
    fn field_run(&mut self, content: impl FnOnce(&mut XmlWriter)) {
        self.flush();
        self.w.start("m:r", &[]);
        self.w.start("m:rPr", &[]);
        self.w.empty("m:nor", &[]);
        self.w.end("m:rPr");
        (self.props)(self.w, RunLook::default());
        content(self.w);
        self.w.end("m:r");
    }

    /// A bookmark's start among the runs.
    fn bookmark_start(&mut self, id: u32, name: &str) {
        self.w.empty(
            "w:bookmarkStart",
            &[("w:id", &id.to_string()), ("w:name", name)],
        );
    }

    /// A bookmark's end among the runs.
    fn bookmark_end(&mut self, id: u32) {
        self.w.empty("w:bookmarkEnd", &[("w:id", &id.to_string())]);
    }

    /// An argument element (`m:e`, `m:num`, `m:sub`, …) holding a row.
    fn arg(&mut self, name: &str, nodes: &[Node], align: bool) {
        self.flush();
        if nodes.is_empty() {
            self.w.empty(name, &[]);
            return;
        }
        self.w.start(name, &[]);
        self.row(nodes, align);
        self.flush();
        self.w.end(name);
    }

    /// An argument element holding a row as [`Writer::spaced_row`] takes it.
    fn spaced_arg(&mut self, name: &str, nodes: &[Node], spaces: &[Option<char>]) {
        self.flush();
        if nodes.is_empty() && spaces.iter().all(Option::is_none) {
            self.w.empty(name, &[]);
            return;
        }
        self.w.start(name, &[]);
        self.spaced_row(nodes, spaces, false);
        self.flush();
        self.w.end(name);
    }

    /// The `m:e` of an operator, its operand. The space after it is written
    /// by the row it is part of.
    /// `spaces` are those before its nodes.
    fn operand(&mut self, nodes: &[Node], spaces: &[Option<char>]) {
        let mut spaces = spaces.to_vec();
        spaces.push(None);
        // The operator brings the thin space of a differential.
        if let Some(Node::Differential(_)) = nodes.first() {
            spaces[0] = None;
        }
        self.spaced_arg("m:e", nodes, &spaces);
    }

    /// A space, if any, as normal text, which keeps it.
    fn space(&mut self, space: Option<char>) {
        if let Some(space) = space {
            self.atom(space.encode_utf8(&mut [0; 4]), Kind::Text);
        }
    }

    /// An argument element of a script or a limit.
    fn script(&mut self, name: &str, nodes: &[Node]) {
        let saved = std::mem::replace(&mut self.script, true);
        self.at(self.level.script(), |this| this.arg(name, nodes, false));
        self.script = saved;
    }

    /// An argument element of an optional script.
    fn opt(&mut self, name: &str, row: Option<&Row>) {
        self.script(name, row.map_or(&[], Row::nodes));
    }

    /// The nodes of a row, with numbers a script placed as the nodes they
    /// are and number literals in the formula's format. An operator before
    /// its operand is a function of it (`m:func`), and an n-ary operator
    /// takes the operand after it as its `m:e`.
    fn row(&mut self, nodes: &[Node], align: bool) {
        let flat = flat(nodes);
        let nodes = folio_math::number::format_numbers(&flat, &self.number);
        let (nodes, mut spaces) = office_row(&nodes, self.script);
        if align {
            // What an odd point aligns starts at it, so a space before that
            // goes before the point, as in layout.
            let points = (0..nodes.len()).filter(|&i| matches!(nodes[i], Node::AlignPoint(_)));
            for point in points.step_by(2) {
                if spaces.get(point + 1).is_some_and(Option::is_some) {
                    spaces.swap(point, point + 1);
                }
            }
        }
        self.spaced_row(&nodes, &spaces, align);
    }

    /// The nodes of a row as [`office_row`] gives them, with the space before
    /// each and the one at the end.
    fn spaced_row(&mut self, nodes: &[Node], spaces: &[Option<char>], align: bool) {
        let mut i = 0;
        while i < nodes.len() {
            let node = &nodes[i];
            self.space(spaces[i]);
            match node {
                Node::Nary(nary) => {
                    let end = operand_run(nodes, i + 1);
                    self.nary(nary, &nodes[i + 1..end], &spaces[i + 1..end]);
                    i = end;
                }
                Node::Operator(_) | Node::Attach(_) if function_name(node) => {
                    let end = operand(nodes, i + 1);
                    if end > i + 1 {
                        self.func(node, &nodes[i + 1..end], &spaces[i + 1..end]);
                        i = end;
                    } else {
                        self.node(node, align);
                        i += 1;
                    }
                }
                _ => {
                    self.node(node, align);
                    i += 1;
                }
            }
        }
        self.space(spaces[nodes.len()]);
    }

    fn node(&mut self, node: &Node, align: bool) {
        match node {
            Node::Ident(atom) => self.atom(&atom.text, Kind::Letter),
            Node::Number(atom) => self.digits(&atom.text),
            Node::Symbol(atom) | Node::Middle(atom) => {
                // A unit's symbol (`kg`) and other letters that are no
                // variable are upright, as layout sets them.
                let kind = match atom.text.chars().any(char::is_alphabetic) {
                    true => Kind::Upright,
                    false => Kind::Plain,
                };
                self.atom(&atom.text, kind);
            }
            Node::Text(atom) => self.atom(&atom.text, Kind::Text),
            Node::Operator(op) => self.atom(&op.name, Kind::Upright),
            Node::Differential(_) => self.atom("d", Kind::Upright),
            Node::AlignPoint(_) => {
                if align && self.cases {
                    self.atom(CASES_SPACE, Kind::Text);
                    self.atom("&&", Kind::Mark);
                } else if align {
                    self.atom("&", Kind::Mark);
                }
            }
            Node::Frac(frac) => {
                self.flush();
                self.w.start("m:f", &[]);
                // A linear fraction, set on the line with a solidus:
                // `m/s²` (D-1647-1).
                if frac.linear {
                    self.w.start("m:fPr", &[]);
                    self.w.empty("m:type", &[("m:val", "lin")]);
                    self.w.end("m:fPr");
                    let saved = std::mem::replace(&mut self.fraction, true);
                    self.arg("m:num", frac.num.nodes(), false);
                    self.arg("m:den", frac.den.nodes(), false);
                    self.fraction = saved;
                } else {
                    self.parts(&frac.num, &frac.den);
                }
                self.w.end("m:f");
            }
            Node::Binom(binom) => {
                self.flush();
                self.w.start("m:d", &[]);
                self.w.start("m:e", &[]);
                self.w.start("m:f", &[]);
                self.w.start("m:fPr", &[]);
                self.w.empty("m:type", &[("m:val", "noBar")]);
                self.w.end("m:fPr");
                self.parts(&binom.upper, &binom.lower);
                self.w.end("m:f");
                self.w.end("m:e");
                self.w.end("m:d");
            }
            Node::Attach(attach) => self.attach(attach),
            Node::Nary(nary) => self.nary(nary, &[], &[]),
            Node::Root(root) => {
                self.flush();
                self.w.start("m:rad", &[]);
                if root.index.is_none() {
                    self.w.start("m:radPr", &[]);
                    self.w.empty("m:degHide", &[("m:val", "1")]);
                    self.w.end("m:radPr");
                }
                self.opt("m:deg", root.index.as_ref());
                self.arg("m:e", root.radicand.nodes(), false);
                self.w.end("m:rad");
            }
            // Word sizes the delimiters of an `m:d` by the formula's own
            // size, whatever its `m:ctrlPr` says, so around larger letters
            // they are characters among them, unless they must grow.
            Node::Delimited(delimited)
                if self.size() != RunSize::Text && !tall_row(&delimited.body) =>
            {
                let end = |this: &mut Self, c: Option<char>| {
                    if let Some(c) = c {
                        this.atom(c.encode_utf8(&mut [0; 4]), Kind::Plain);
                    }
                };
                end(self, delimited.open);
                self.row(delimited.body.nodes(), false);
                end(self, delimited.close);
            }
            Node::Delimited(delimited) => {
                // The body parted at its middle delimiters.
                let nodes = flat(delimited.body.nodes());
                let nodes = folio_math::number::format_numbers(&nodes, &self.number);
                let (nodes, spaces) = office_row(&nodes, self.script);
                let mut parts: Vec<std::ops::Range<usize>> = Vec::new();
                let mut sep = None;
                let mut start = 0;
                // An `m:d` has one separator: middle delimiters other than
                // the first one's stay in their part as symbols.
                for (i, node) in nodes.iter().enumerate() {
                    if let Node::Middle(atom) = node
                        && sep.as_ref().is_none_or(|sep| *sep == atom.text)
                    {
                        parts.push(start..i);
                        sep.get_or_insert_with(|| atom.text.clone());
                        start = i + 1;
                    }
                }
                parts.push(start..nodes.len());
                self.delimited(delimited.open, delimited.close, sep.as_deref(), |this| {
                    for part in parts {
                        // The spaces beside a separator are its parts'.
                        let spaces = &spaces[part.start..=part.end];
                        this.spaced_arg("m:e", &nodes[part], spaces);
                    }
                });
            }
            Node::Matrix(matrix) => {
                // An `aligned` inside a line: one column whose cells align.
                let aligned = matrix.rows.iter().all(|cells| cells.len() == 1)
                    && matrix.rows.iter().flatten().any(|cell| {
                        cell.nodes()
                            .iter()
                            .any(|n| matches!(n, Node::AlignPoint(_)))
                    });
                let body = |this: &mut Self| {
                    this.at(Level::Text, |this| {
                        if aligned {
                            let saved = std::mem::replace(&mut this.cases, false);
                            this.eq_arr(matrix.rows.iter().flatten(), true, &[]);
                            this.cases = saved;
                        } else {
                            this.matrix(&matrix.rows, &matrix.align);
                        }
                    });
                };
                if matrix.open.is_none() && matrix.close.is_none() {
                    body(self);
                } else {
                    self.delimited(matrix.open, matrix.close, None, |this| {
                        this.flush();
                        this.w.start("m:e", &[]);
                        body(this);
                        this.w.end("m:e");
                    });
                }
            }
            Node::Cases(cases) => {
                self.delimited(Some('{'), None, None, |this| {
                    this.flush();
                    this.w.start("m:e", &[]);
                    this.at(Level::Text, |this| {
                        let saved = std::mem::replace(&mut this.cases, true);
                        this.eq_arr(cases.cases.iter(), true, &[]);
                        this.cases = saved;
                    });
                    this.w.end("m:e");
                });
            }
            Node::Accent(accent) => self.accent(accent.accent, &accent.base),
            Node::Vector(vector) => {
                let sty = match self.vector {
                    VectorStyle::BoldUpright => Some(Sty::Bold),
                    VectorStyle::BoldItalic => Some(Sty::BoldItalic),
                    VectorStyle::Arrow => self.style.sty,
                };
                let saved = self.style;
                self.style.sty = sty;
                match (vector.unit, self.vector) {
                    (true, _) => self.accent('\u{302}', &vector.base),
                    (false, VectorStyle::Arrow) => self.accent('\u{20D7}', &vector.base),
                    (false, _) => self.row(vector.base.nodes(), false),
                }
                self.style = saved;
            }
            Node::Decoration(decoration) => self.decoration(decoration),
            Node::Styled(styled) => {
                let saved = self.style;
                self.style = match styled.variant {
                    MathVariant::Upright => Style {
                        sty: Some(Sty::Plain),
                        scr: None,
                    },
                    MathVariant::Italic => Style {
                        sty: Some(Sty::Italic),
                        scr: None,
                    },
                    MathVariant::Bold => Style {
                        sty: Some(Sty::Bold),
                        scr: None,
                    },
                    MathVariant::Calligraphic => script("script"),
                    MathVariant::Fraktur => script("fraktur"),
                    MathVariant::DoubleStruck => script("double-struck"),
                    MathVariant::SansSerif => script("sans-serif"),
                    MathVariant::Monospace => script("monospace"),
                };
                self.row(styled.body.nodes(), false);
                self.style = saved;
            }
            Node::Boxed(boxed) => {
                self.flush();
                self.w.start("m:borderBox", &[]);
                self.arg("m:e", boxed.body.nodes(), false);
                self.w.end("m:borderBox");
            }
            Node::Cancel(cancel) => {
                self.flush();
                self.w.start("m:borderBox", &[]);
                self.w.start("m:borderBoxPr", &[]);
                for side in ["m:hideTop", "m:hideBot", "m:hideLeft", "m:hideRight"] {
                    self.w.empty(side, &[("m:val", "1")]);
                }
                if matches!(cancel.stroke, CancelStroke::Up | CancelStroke::Cross) {
                    self.w.empty("m:strikeBLTR", &[("m:val", "1")]);
                }
                if matches!(cancel.stroke, CancelStroke::Down | CancelStroke::Cross) {
                    self.w.empty("m:strikeTLBR", &[("m:val", "1")]);
                }
                self.w.end("m:borderBoxPr");
                self.arg("m:e", cancel.body.nodes(), false);
                self.w.end("m:borderBox");
            }
            Node::Phantom(phantom) => {
                self.flush();
                self.w.start("m:phant", &[]);
                self.w.start("m:phantPr", &[]);
                self.w.empty("m:show", &[("m:val", "0")]);
                match (phantom.width, phantom.height) {
                    // Its height only.
                    (false, true) => self.w.empty("m:zeroWid", &[("m:val", "1")]),
                    // Its width only.
                    (true, false) => {
                        self.w.empty("m:zeroAsc", &[("m:val", "1")]);
                        self.w.empty("m:zeroDesc", &[("m:val", "1")]);
                    }
                    _ => {}
                }
                self.w.end("m:phantPr");
                self.arg("m:e", phantom.body.nodes(), false);
                self.w.end("m:phant");
            }
            Node::Limits(limits) => self.row(limits.body.nodes(), false),
            Node::Script(script) => self.row(script.body.nodes(), align),
            // A maths function's call writes the nodes it answered (SPEC
            // §8.4), as if they stood in its place.
            Node::Call(call) => self.row(call.body.nodes(), align),
            Node::CallArg(arg) => self.row(arg.body.nodes(), align),
        }
    }

    /// A number, in a bold formula with its decimal marker as normal text:
    /// Word and PowerPoint set a space after a point or a comma in the
    /// math's bold styles (`2. 5`), as after punctuation (measured, #2056).
    fn digits(&mut self, text: &str) {
        let regular = matches!(self.style.scr, Some("double-struck" | "monospace"));
        // PowerPoint sets normal text in smaller parts at full size.
        let full = self.upright_text && self.small();
        if !self.bold || regular || full {
            return self.atom(text, Kind::Plain);
        }
        let marker = self.number.decimal_marker;
        for piece in text.split_inclusive(marker) {
            let digits = piece.strip_suffix(marker);
            self.atom(digits.unwrap_or(piece), Kind::Plain);
            if digits.is_some() {
                self.atom(&piece[piece.len() - marker.len_utf8()..], Kind::Text);
            }
        }
    }

    /// Whether the nodes written now stand smaller than the formula's own.
    fn small(&self) -> bool {
        self.script || (self.fraction && !self.display)
    }

    /// An atom: a run of text, joined to the run before where their
    /// properties are alike.
    fn atom(&mut self, text: &str, kind: Kind) {
        if text.is_empty() {
            return;
        }
        if kind == Kind::Text && self.upright_text && self.small() {
            return self.atom(&upright(text), Kind::Quoted);
        }
        let boxed = self.array && kind != Kind::Mark && text.contains(['&', '#']);
        let props = match kind {
            Kind::Text => RunProps {
                boxed,
                sty: None,
                scr: None,
                nor: true,
                letter: false,
            },
            Kind::Quoted => RunProps {
                boxed,
                sty: Some(Sty::Plain),
                scr: None,
                nor: false,
                letter: false,
            },
            _ => RunProps {
                boxed,
                sty: self.style.sty.or(match kind {
                    Kind::Upright => Some(Sty::Plain),
                    _ => None,
                }),
                scr: self.style.scr,
                nor: false,
                letter: kind == Kind::Letter,
            },
        };
        match &mut self.pending {
            Some((pending, buffer)) if *pending == props => {
                buffer.push_str(text);
            }
            _ => {
                self.flush();
                self.pending = Some((props, text.to_owned()));
            }
        }
    }

    /// Writes the pending run.
    fn flush(&mut self) {
        let Some((mut props, text)) = self.pending.take() else {
            return;
        };
        // Those alphabets have no bold letters, and stay regular as layout
        // sets them.
        let bold = self.bold && !matches!(props.scr, Some("double-struck" | "monospace"));
        if bold && !props.nor {
            props.sty = Some(props.bolder());
        }
        if props.boxed {
            self.w.start("m:box", &[]);
            self.w.start("m:e", &[]);
        }
        self.w.start("m:r", &[]);
        if props.nor || props.sty.is_some() || props.scr.is_some() {
            self.w.start("m:rPr", &[]);
            if props.nor {
                self.w.empty("m:nor", &[]);
            } else {
                if let Some(scr) = props.scr {
                    self.w.empty("m:scr", &[("m:val", scr)]);
                }
                if let Some(sty) = props.sty {
                    self.w.empty("m:sty", &[("m:val", sty.val())]);
                }
            }
            self.w.end("m:rPr");
        }
        let (italic, bold) = match props.sty {
            Some(Sty::Plain) => (false, false),
            Some(Sty::Bold) => (false, true),
            Some(Sty::Italic) => (true, false),
            Some(Sty::BoldItalic) => (true, true),
            None => (props.italic(), bold),
        };
        let look = RunLook {
            italic,
            bold,
            size: self.size(),
        };
        (self.props)(self.w, look);
        self.w
            .text_element("m:t", &[("xml:space", "preserve")], &text);
        self.w.end("m:r");
        if props.boxed {
            self.w.end("m:e");
            self.w.end("m:box");
        }
        self.text.push_str(&text);
    }

    /// A base with attachments: limits below and above it where layout
    /// sets them so, else scripts, after pre-scripts.
    fn attach(&mut self, attach: &Attach) {
        self.flush();
        let pre = attach.pre_sub.is_some() || attach.pre_sup.is_some();
        if pre {
            self.w.start("m:sPre", &[]);
            self.opt("m:sub", attach.pre_sub.as_ref());
            self.opt("m:sup", attach.pre_sup.as_ref());
            self.w.start("m:e", &[]);
        }
        let limits = has_limits(attach, self.display || self.level == Level::Display);
        // Primes, then the superscript, as one superscript.
        let mut sup: Vec<Node> = Vec::new();
        if attach.primes > 0 {
            let primes = "′".repeat(usize::from(attach.primes));
            sup.push(Node::symbol_text(primes.into(), attach.span));
        }
        if let Some(row) = &attach.sup {
            sup.extend(row.nodes().iter().cloned());
        }
        let sub = attach.sub.as_ref().map(|row| row.nodes());
        let sup = (attach.sup.is_some() || attach.primes > 0).then_some(&sup[..]);
        if limits {
            let base = match attach.base.single() {
                Some(Node::Limits(limits)) => limits.body.nodes(),
                _ => attach.base.nodes(),
            };
            if sup.is_some() {
                self.w.start("m:limUpp", &[]);
                self.w.start("m:e", &[]);
            }
            match sub {
                Some(sub) => {
                    self.w.start("m:limLow", &[]);
                    self.arg("m:e", base, false);
                    self.script("m:lim", sub);
                    self.w.end("m:limLow");
                }
                None => {
                    self.row(base, false);
                    self.flush();
                }
            }
            if let Some(sup) = sup {
                self.w.end("m:e");
                self.script("m:lim", sup);
                self.w.end("m:limUpp");
            }
        } else {
            let name = match (sub.is_some(), sup.is_some()) {
                (true, true) => Some("m:sSubSup"),
                (true, false) => Some("m:sSub"),
                (false, true) => Some("m:sSup"),
                (false, false) => None,
            };
            match name {
                Some(name) => {
                    self.w.start(name, &[]);
                    self.arg("m:e", attach.base.nodes(), false);
                    if let Some(sub) = sub {
                        self.script("m:sub", sub);
                    }
                    if let Some(sup) = sup {
                        self.script("m:sup", sup);
                    }
                    self.w.end(name);
                }
                None => {
                    self.row(attach.base.nodes(), false);
                    self.flush();
                }
            }
        }
        if pre {
            self.w.end("m:e");
            self.w.end("m:sPre");
        }
    }

    /// An n-ary operator with its limits and the operand after it, its
    /// sign as tall as a display's where it is set as one. Its limits stay
    /// beside it in an inline formula, where Word and PowerPoint set them
    /// so whatever `m:limLoc` says (#1333).
    fn nary(&mut self, nary: &folio_math::Nary, operand: &[Node], spaces: &[Option<char>]) {
        self.flush();
        let below = self.display && !folio_math::is_integral(nary.op);
        let size = match self.level {
            Level::Display => RunSize::Sign,
            _ => self.size(),
        };
        let mut op = [0; 4];
        self.w.start("m:nary", &[]);
        self.w.start("m:naryPr", &[]);
        self.w
            .empty("m:chr", &[("m:val", nary.op.encode_utf8(&mut op))]);
        self.w.empty(
            "m:limLoc",
            &[("m:val", if below { "undOvr" } else { "subSup" })],
        );
        if nary.sub.is_none() {
            self.w.empty("m:subHide", &[("m:val", "1")]);
        }
        if nary.sup.is_none() {
            self.w.empty("m:supHide", &[("m:val", "1")]);
        }
        // The size of its sign.
        if size != RunSize::Text {
            self.w.start("m:ctrlPr", &[]);
            let look = RunLook {
                italic: true,
                size,
                ..RunLook::default()
            };
            (self.props)(self.w, look);
            self.w.end("m:ctrlPr");
        }
        self.w.end("m:naryPr");
        self.opt("m:sub", nary.sub.as_ref());
        self.opt("m:sup", nary.sup.as_ref());
        self.operand(operand, spaces);
        self.w.end("m:nary");
    }

    /// A function: an operator, or an operator with scripts or limits, and
    /// its operand.
    fn func(&mut self, name: &Node, operand: &[Node], spaces: &[Option<char>]) {
        self.flush();
        self.w.start("m:func", &[]);
        self.w.start("m:fName", &[]);
        self.node(name, false);
        self.flush();
        self.w.end("m:fName");
        self.operand(operand, spaces);
        self.w.end("m:func");
    }

    /// An `m:d` of delimiters, written by `body`.
    fn delimited(
        &mut self,
        open: Option<char>,
        close: Option<char>,
        sep: Option<&str>,
        body: impl FnOnce(&mut Self),
    ) {
        self.flush();
        self.w.start("m:d", &[]);
        let (open, close) = (
            open.map(String::from).unwrap_or_default(),
            close.map(String::from).unwrap_or_default(),
        );
        if open != "(" || close != ")" || sep.is_some() {
            self.w.start("m:dPr", &[]);
            self.w.empty("m:begChr", &[("m:val", &open)]);
            if let Some(sep) = sep {
                self.w.empty("m:sepChr", &[("m:val", sep)]);
            }
            self.w.empty("m:endChr", &[("m:val", &close)]);
            self.w.end("m:dPr");
        }
        body(self);
        self.flush();
        self.w.end("m:d");
    }

    /// An `m:m`, its rows as long as its longest, its columns aligned.
    fn matrix(&mut self, rows: &[Vec<Row>], align: &[ColumnAlign]) {
        self.flush();
        let columns = rows.iter().map(Vec::len).max().unwrap_or(0);
        if columns == 0 {
            return;
        }
        self.w.start("m:m", &[]);
        self.w.start("m:mPr", &[]);
        self.w.start("m:mcs", &[]);
        let jc = |c: usize| match align.get(c).copied().unwrap_or_default() {
            ColumnAlign::Left => "left",
            ColumnAlign::Center => "center",
            ColumnAlign::Right => "right",
        };
        let mut c = 0;
        while c < columns {
            let mut count = 1;
            while c + count < columns && jc(c + count) == jc(c) {
                count += 1;
            }
            self.w.start("m:mc", &[]);
            self.w.start("m:mcPr", &[]);
            self.w.empty("m:count", &[("m:val", &count.to_string())]);
            self.w.empty("m:mcJc", &[("m:val", jc(c))]);
            self.w.end("m:mcPr");
            self.w.end("m:mc");
            c += count;
        }
        self.w.end("m:mcs");
        self.w.end("m:mPr");
        for cells in rows {
            self.w.start("m:mr", &[]);
            for c in 0..columns {
                match cells.get(c) {
                    Some(cell) => self.arg("m:e", cell.nodes(), false),
                    None => self.arg("m:e", &[], false),
                }
            }
            self.w.end("m:mr");
        }
        self.w.end("m:m");
    }

    /// An accent over a base.
    fn accent(&mut self, accent: char, base: &Row) {
        self.flush();
        let mut buf = [0; 4];
        self.w.start("m:acc", &[]);
        self.w.start("m:accPr", &[]);
        self.w
            .empty("m:chr", &[("m:val", accent.encode_utf8(&mut buf))]);
        self.w.end("m:accPr");
        self.arg("m:e", base.nodes(), false);
        self.w.end("m:acc");
    }

    /// A line or a brace over or under a body, with its annotation as a
    /// limit.
    fn decoration(&mut self, decoration: &folio_math::Decoration) {
        self.flush();
        let over = decoration.kind.is_over();
        let limit = if over { "m:limUpp" } else { "m:limLow" };
        if decoration.annotation.is_some() {
            self.w.start(limit, &[]);
            self.w.start("m:e", &[]);
        }
        let pos = if over { "top" } else { "bot" };
        match decoration.kind {
            DecorationKind::Overline | DecorationKind::Underline => {
                self.w.start("m:bar", &[]);
                self.w.start("m:barPr", &[]);
                self.w.empty("m:pos", &[("m:val", pos)]);
                self.w.end("m:barPr");
                self.arg("m:e", decoration.body.nodes(), false);
                self.w.end("m:bar");
            }
            kind => {
                let chr = match kind {
                    DecorationKind::Overbrace => "⏞",
                    DecorationKind::Underbrace => "⏟",
                    DecorationKind::Overbracket => "⎴",
                    _ => "⎵",
                };
                self.w.start("m:groupChr", &[]);
                self.w.start("m:groupChrPr", &[]);
                self.w.empty("m:chr", &[("m:val", chr)]);
                self.w.empty("m:pos", &[("m:val", pos)]);
                self.w
                    .empty("m:vertJc", &[("m:val", if over { "bot" } else { "top" })]);
                self.w.end("m:groupChrPr");
                self.arg("m:e", decoration.body.nodes(), false);
                self.w.end("m:groupChr");
            }
        }
        if let Some(annotation) = &decoration.annotation {
            self.w.end("m:e");
            self.script("m:lim", annotation.nodes());
            self.w.end(limit);
        }
    }
}

/// What kind of atom a run holds.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Kind {
    /// A variable's letter, italic by default.
    Letter,
    /// A number or a symbol, as the math sets it.
    Plain,
    /// Upright: an operator's name, the differential, a unit.
    Upright,
    /// Quoted text, as normal text.
    Text,
    /// Quoted text as upright letters of the math ([`upright`]).
    Quoted,
    /// An `&` or a `#` that an `m:eqArr` reads: an alignment point, or the
    /// start of a row's number.
    Mark,
}

/// Quoted text as letters of the math ([`Math::upright_text`]), with the
/// characters that PowerPoint reads as math changed for ones it draws as
/// text does: a hyphen would be a minus sign and an apostrophe a prime,
/// and a space after a comma or a full stop is lost, a no-break one too,
/// where a three-per-em space stays. One that starts the text may stand
/// after such a character of the formula, so it is written alike.
fn upright(text: &str) -> String {
    let mut before = None;
    text.chars()
        .map(|c| match (before.replace(c), c) {
            (None | Some(',' | '.'), ' ' | '\u{a0}') => '\u{2004}',
            (_, '-') => '\u{2010}',
            (_, '\'') => '\u{2019}',
            (_, c) => c,
        })
        .collect()
}

fn script(scr: &'static str) -> Style {
    Style {
        sty: Some(Sty::Plain),
        scr: Some(scr),
    }
}

/// The nodes with each number a script placed, each call of a maths
/// function and each argument it placed as the nodes it is.
fn flat(nodes: &[Node]) -> Vec<Node> {
    let mut out = Vec::with_capacity(nodes.len());
    for node in nodes {
        match node.flat_body() {
            Some(body) => out.extend(flat(body.nodes())),
            None => out.push(node.clone()),
        }
    }
    out
}

impl Math {
    /// Whether it holds what stands taller than letters with scripts.
    pub(crate) fn tall(&self) -> bool {
        fn limits(row: &Row, display: bool) -> bool {
            row.nodes().iter().any(|node| {
                matches!(node, Node::Attach(attach) if has_limits(attach, display))
                    || node.rows().into_iter().any(|row| limits(row, display))
            })
        }
        let display = self.display || self.enlarge.is_some();
        let lines = self.formula.lines();
        lines.len() > 1
            || lines
                .iter()
                .any(|line| tall_row(&line.row) || limits(&line.row, display))
    }

    /// Whether it holds a small fraction on its line, and whether it holds
    /// one in a root there: Cambria Math sets their parts further apart than
    /// Folio. Those in scripts, limits, notes and cells do not count.
    pub(crate) fn small_fractions(&self) -> (bool, bool) {
        let mut found = (false, false);
        if let ([line], false, None) = (self.formula.lines(), self.display, self.enlarge) {
            find_fractions(&line.row, false, &mut found);
        }
        found
    }
}

/// Whether a formula set in a line of text has a stacked fraction on that
/// line, not in a script, a limit or a cell.
pub fn has_fraction(formula: &Formula) -> bool {
    let mut found = (false, false);
    for line in formula.lines() {
        find_fractions(&line.row, false, &mut found);
    }
    found.0
}

/// Notes in `found` whether a row holds a fraction on its line, and whether
/// one in a root there.
fn find_fractions(row: &Row, rooted: bool, found: &mut (bool, bool)) {
    for node in row.nodes() {
        match node {
            Node::Frac(frac) if frac.linear => {}
            Node::Frac(_) | Node::Binom(_) => match rooted {
                true => found.1 = true,
                false => found.0 = true,
            },
            Node::Root(root) => find_fractions(&root.radicand, true, found),
            Node::Attach(attach) => find_fractions(&attach.base, rooted, found),
            Node::Decoration(decoration) => find_fractions(&decoration.body, rooted, found),
            Node::Limits(_) | Node::Nary(_) | Node::Matrix(_) | Node::Cases(_) => {}
            node => {
                for row in node.rows() {
                    find_fractions(row, rooted, found);
                }
            }
        }
    }
}

/// Whether scripts stand above and below their base, as limits do, in
/// display style or not.
fn has_limits(attach: &Attach, display: bool) -> bool {
    match attach.base.single() {
        Some(Node::Operator(op)) => op.limits && display,
        Some(Node::Symbol(atom)) => atom.class == MathClass::Relation,
        Some(Node::Limits(_)) => true,
        _ => false,
    }
}

/// Whether a row holds what stands taller than letters with scripts, which
/// delimiters around it grow with.
fn tall_row(row: &Row) -> bool {
    row.nodes().iter().any(|node| match node {
        Node::Frac(frac) if !frac.linear => true,
        Node::Binom(_)
        | Node::Nary(_)
        | Node::Root(_)
        | Node::Matrix(_)
        | Node::Cases(_)
        | Node::Decoration(_)
        | Node::Boxed(_)
        | Node::Limits(_) => true,
        node => node.rows().into_iter().any(tall_row),
    })
}

/// Whether a node names a function: an operator, alone or with scripts
/// or limits.
fn function_name(node: &Node) -> bool {
    match node {
        Node::Operator(_) => true,
        Node::Attach(attach) => {
            attach.pre_sub.is_none()
                && attach.pre_sup.is_none()
                && matches!(attach.base.single(), Some(Node::Operator(_)))
        }
        _ => false,
    }
}

/// Whether a node can be an operand: anything but an operator, a
/// relation, punctuation, a closing delimiter or an alignment point.
fn is_operand(node: &Node) -> bool {
    match node {
        Node::Symbol(atom) | Node::Middle(atom) => {
            !atom.text.chars().all(char::is_whitespace)
                && !matches!(
                    atom.class,
                    MathClass::Binary
                        | MathClass::Relation
                        | MathClass::Punctuation
                        | MathClass::Closing
                        | MathClass::Vary
                        | MathClass::Large
                        | MathClass::Space
                        | MathClass::Fence
                )
        }
        Node::AlignPoint(_) | Node::Nary(_) => false,
        // A number, and a comma between numbers, which is a decimal
        // marker once the numbers are formatted.
        Node::Number(_) => true,
        _ => true,
    }
}

/// Where the operand that starts at `i` ends: after the one node it is,
/// or after the closing delimiter that matches an opening one; `i` where
/// no operand starts there.
fn operand(nodes: &[Node], i: usize) -> usize {
    let Some(node) = nodes.get(i) else {
        return i;
    };
    if let Node::Symbol(atom) = node
        && atom.class == MathClass::Opening
    {
        let mut depth = 0usize;
        for (j, node) in nodes.iter().enumerate().skip(i) {
            if let Node::Symbol(atom) = node {
                match atom.class {
                    MathClass::Opening => depth += 1,
                    MathClass::Closing => {
                        depth = depth.saturating_sub(1);
                        if depth == 0 {
                            return j + 1;
                        }
                    }
                    _ => {}
                }
            }
        }
        return nodes.len();
    }
    // A number with a decimal comma is three nodes: `0`, `,`, `5`.
    if let Node::Number(_) = node {
        let mut end = i + 1;
        while let [Node::Number(comma), Node::Number(_), ..] = &nodes[end.min(nodes.len())..]
            && comma.text == ","
        {
            end += 2;
        }
        return end;
    }
    if is_operand(node) { i + 1 } else { i }
}

/// Where the operands that start at `i` end: the term an n-ary operator
/// acts on, up to the next operator, relation or punctuation.
fn operand_run(nodes: &[Node], i: usize) -> usize {
    let mut end = i;
    // Spaces and a sign before the term are part of it: `∫ \, f`, `∑ −a`.
    while let Some(Node::Symbol(atom)) = nodes.get(end)
        && (atom.text.chars().all(char::is_whitespace) || atom.class == MathClass::Space)
    {
        end += 1;
    }
    if let Some(Node::Symbol(atom)) = nodes.get(end)
        && matches!(atom.text.as_str(), "−" | "-" | "+" | "±" | "∓")
        && end + 1 < nodes.len()
    {
        end += 1;
    }
    let start = end;
    loop {
        // Another n-ary operator takes its own term with it: `∑ ∑ a`.
        if let Some(Node::Nary(_)) = nodes.get(end) {
            end = operand_run(nodes, end + 1);
            continue;
        }
        let next = operand(nodes, end);
        if next == end {
            // Nothing but spaces or a sign: no term.
            return if end == start { i } else { end };
        }
        end = next;
    }
}

#[cfg(test)]
mod tests {
    use folio_math::layout::VectorStyle;
    use folio_syntax::Span;

    use super::*;

    #[test]
    fn small_fractions_are_those_on_the_line() {
        for (latex, found) in [
            ("v = \\frac{F}{2}", (true, false)),
            ("\\left(\\frac{p}{q}\\right)^2", (true, false)),
            ("\\binom{n}{k}", (true, false)),
            ("\\sqrt{\\frac{l}{g}}", (false, true)),
            ("\\frac{F}{2} = \\sqrt{\\frac{l}{g}}", (true, true)),
            ("x^{\\frac{1}{2}}", (false, false)),
            ("\\underbrace{x}_{\\frac{1}{2}}", (false, false)),
            ("\\sqrt{\\sqrt{x}}", (false, false)),
        ] {
            let mut math = Math {
                formula: folio_math::tex::parse(latex, Span::detached(), 256).unwrap(),
                number: NumberFormat::POINT,
                vector: VectorStyle::BoldUpright,
                bold: false,
                line: None,
                display: false,
                enlarge: None,
                upright_text: false,
                paragraph: false,
                provenance: ProvenanceId(0),
            };
            assert_eq!(math.small_fractions(), found, "{latex}");
            // A display's are as large as its text.
            math.display = true;
            assert_eq!(math.small_fractions(), (false, false), "{latex}");
        }
    }
}
