//! The reference document of SPEC §14.1 (100 A4 pages with 30 figures, 400
//! display equations and 20 tables, and footnotes) and smaller documents of
//! the same make-up, generated deterministically, and a generated exam
//! paper written with the exam component (SPEC §13.1), for the benchmarks.
//!
//! Tables are `#grid` tables with a header row; every fourth, from the
//! second, is longer than a page, so it breaks across pages and its header
//! repeats. Display equations are numbered formulas, and running text holds
//! inline ones.
//!
//! Figures are real figures with a caption, and floats (SPEC §7.5): most
//! are placed where they stand when they fit there (`auto`), every fifth
//! from the first at the top of a page and every fifth from the third at
//! its foot. Their bodies are text until graphics land (M4). When graphics land, replace the stand-in in
//! `Generator::figure` and re-tune [`CHARS_PER_PAGE`] so that the page
//! count stays on target (`tests/refdoc.rs` checks it).
//!
//! Footnotes hang from sentences of the running text, spread over the
//! pages as the other items are; one in ten is long enough that it may
//! split across pages (SPEC §7.8).
//!
//! [`generate_paper`] writes a question paper and its mark scheme in a
//! numbering group: questions and parts with marks, answers that are ruled
//! answer space or measured answer space in the paper, mark codes and notes,
//! tables, display equations, a block the paper hides, a project element
//! with a render template, references and the paper's total.

use std::collections::BTreeMap;
use std::fmt::Write as _;

use crate::corpus::Project;

/// The make-up of a generated document.
#[derive(Debug, Copy, Clone, Eq, PartialEq, Hash)]
pub struct Spec {
    /// The number of A4 pages to fill.
    pub pages: usize,
    /// The number of figures.
    pub figures: usize,
    /// The number of display equations.
    pub equations: usize,
    /// The number of tables.
    pub tables: usize,
    /// The number of footnotes.
    pub footnotes: usize,
}

impl Spec {
    /// The reference document of SPEC §14.1.
    pub const REFERENCE: Self = Self {
        pages: 100,
        figures: 30,
        equations: 400,
        tables: 20,
        footnotes: 60,
    };

    /// The document of the M0 exit check (SPEC §15): ten pages, with the
    /// reference document's proportions.
    pub const M0_EXIT: Self = Self::pages(10);

    /// A document of a number of pages with the reference document's
    /// proportions of figures, equations and tables, rounded down.
    pub const fn pages(pages: usize) -> Self {
        let r = Self::REFERENCE;
        Self {
            pages,
            figures: r.figures * pages / r.pages,
            equations: r.equations * pages / r.pages,
            tables: r.tables * pages / r.pages,
            footnotes: r.footnotes * pages / r.pages,
        }
    }
}

/// About how many characters of running text, with the paragraph breaks
/// and headings, fill one page of the generated document's page set-up,
/// net of its figures, equations and tables. Tuned against the page count
/// that `tests/refdoc.rs` checks.
pub const CHARS_PER_PAGE: usize = 2785;

/// The characters of running text that an item displaces from its page.
const FIGURE_CHARS: usize = 900;
const EQUATION_CHARS: usize = 380;
/// A table's caption and the space around it.
const TABLE_CHARS: usize = 100;
/// A table's row, its header included.
const TABLE_ROW_CHARS: usize = 90;
/// A footnote's note, set smaller at the foot of the page.
const FOOTNOTE_CHARS: usize = 260;
/// The data rows of a long table: about 35 fill a page of the reference
/// document, so it always breaks across pages.
pub const LONG_TABLE_ROWS: usize = 45;

/// The project's manifest: one document, built as PDF.
const MANIFEST: &str = "\
[project]
entry = \"main.fol\"
edition = \"2027\"
compiler = \"0.0.0\"
lang = \"en-GB\"
styles = [\"styles/reference.fsty\"]
";

/// The project's stylesheet: A4, as the exam papers of the corpus.
const STYLESHEET: &str = "\
page { page-size: A4; margin-top: 20mm; margin-bottom: 20mm; margin-inner: 20mm; margin-outer: 20mm; }
doc { font: \"STIX Two Text\"; font-size: 11pt; justify: true; hyphenate: true; }
heading { font: \"Source Sans 3\"; space-before: 12pt; space-after: 6pt; keep-with-next: true; }
heading[level=1] { font-size: 17pt; }
heading[level=2] { font-size: 13pt; }
heading[level=3] { font-size: 11pt; }
figure { space-before: 8pt; space-after: 8pt; }
figure.top { placement: top; }
figure.bottom { placement: bottom; }
grid.results { space-before: 6pt; space-after: 6pt; }
grid.results cell { padding: 1pt 4pt; justify: false; hyphenate: false; }
math { numbering: \"(1)\"; space-before: 6pt; space-after: 6pt; }
";

/// The variants of [`generate_variants`]'s project, as the exam and mark
/// scheme of SPEC §6.1 with a third that shares the mark scheme's answers.
pub const VARIANTS: [&str; 3] = ["exam", "markscheme", "teacher"];

/// The manifest of [`generate_variants`]'s project: [`VARIANTS`], each
/// built as PDF, the mark scheme with a stylesheet overlay.
const VARIANTS_MANIFEST: &str = "\
[variants.exam]
targets = [\"pdf\"]

[variants.markscheme]
targets = [\"pdf\"]
styles = [\"styles/markscheme.fsty\"]

[variants.teacher]
targets = [\"pdf\"]
";

/// The mark scheme's overlay: the whole mark scheme set smaller, so that
/// it is shaped and paginates apart from the other two variants.
const MARKSCHEME_STYLESHEET: &str = "doc { font-size: 10pt; }\n";

/// Generates a document: its project, named `reference` for
/// [`Spec::REFERENCE`] and `refdoc-{pages}` otherwise.
pub fn generate(spec: &Spec) -> Project {
    let name = if *spec == Spec::REFERENCE {
        "reference".to_string()
    } else {
        format!("refdoc-{}", spec.pages)
    };
    Project {
        name,
        manifest: MANIFEST.into(),
        sources: BTreeMap::from([
            ("main.fol".to_string(), Generator::new(false).document(spec)),
            ("styles/reference.fsty".to_string(), STYLESHEET.to_string()),
        ]),
        files: BTreeMap::new(),
    }
}

/// Generates a document with the three [`VARIANTS`] (SPEC §6): the
/// document of [`generate`], which the exam variant shows unchanged, with
/// an answer after the running text of every page that only the mark
/// scheme and teacher variants show. The answers are added to the page's
/// text, so those two variants run a little longer than `spec.pages`. Its project
/// is named as [`generate`]'s with `-variants` appended.
pub fn generate_variants(spec: &Spec) -> Project {
    let mut project = generate(spec);
    project.name.push_str("-variants");
    project.manifest.push('\n');
    project.manifest.push_str(VARIANTS_MANIFEST);
    project
        .sources
        .insert("main.fol".into(), Generator::new(true).document(spec));
    project.sources.insert(
        "styles/markscheme.fsty".into(),
        MARKSCHEME_STYLESHEET.into(),
    );
    project
}

/// The variants of [`generate_paper`]'s project: a question paper and its
/// mark scheme (SPEC §6.1, §13.1), in one numbering group.
pub const PAPER_VARIANTS: [&str; 2] = ["exam", "markscheme"];

/// The number of questions of the paper the benchmarks compile: about ten
/// pages.
pub const PAPER_QUESTIONS: usize = 15;

/// The manifest of [`generate_paper`]'s project.
const PAPER_MANIFEST: &str = "\
[project]
entry = \"main.fol\"
edition = \"2027\"
compiler = \"0.0.0\"
lang = \"en-GB\"
styles = [\"styles/paper.fsty\"]

[variants.exam]
targets = [\"pdf\"]

[variants.markscheme]
targets = [\"pdf\"]

[numbering-groups.paper]
variants = [\"exam\", \"markscheme\"]
shared-counters = [\"question\", \"part\", \"equation\"]
";

/// The paper's stylesheet: the reference document's page and type, a
/// block that the paper hides and the mark scheme shows, and the look and
/// render template of the project's `info` element.
const PAPER_STYLESHEET: &str = "\
page { page-size: A4; margin-top: 20mm; margin-bottom: 20mm; margin-inner: 20mm; margin-outer: 20mm; }
doc { font: \"STIX Two Text\"; font-size: 11pt; justify: true; hyphenate: true; }
heading { font: \"Source Sans 3\"; font-size: 14pt; space-before: 12pt; space-after: 6pt; keep-with-next: true; }
math { numbering: \"(1)\"; space-before: 6pt; space-after: 6pt; }
grid.results { space-before: 6pt; space-after: 6pt; }
grid.results cell { padding: 1pt 4pt; justify: false; hyphenate: false; }

// Guidance for the examiner: blank space of its height in the paper.
figure.examiner { display: hidden; border: 0.5pt solid #808080; padding: 4pt; space-before: 4pt; space-after: 4pt; }
@variant markscheme { figure.examiner { display: block; } }

info { padding: 3mm 4mm; border-left: 1.5pt solid #1f5fa8; background: #e8eef7; space-before: 6pt; space-after: 6pt; }
render info {
  header: row(strong(field(title)));
  body: slot();
}
";

/// Generates a question paper of `questions` questions, written with the
/// exam component, built as a paper and its mark scheme ([`PAPER_VARIANTS`])
/// in one numbering group. Its project is named `paper-{questions}`.
///
/// Its answers are answer space in the paper: ruled lines for those with
/// formulas and measured space for those of text alone, and the paper
/// hides each third question's guidance for the examiner. Only the ruled
/// answer space holds formulas, and inline ones; no display formula is in
/// answer space or hidden content, no formula at all in measured answer
/// space or hidden content, and no footnote anywhere (#564, #565).
pub fn generate_paper(questions: usize) -> Project {
    Project {
        name: format!("paper-{questions}"),
        manifest: PAPER_MANIFEST.into(),
        sources: BTreeMap::from([
            (
                "main.fol".to_string(),
                Generator::new(false).paper(questions),
            ),
            (
                "styles/paper.fsty".to_string(),
                PAPER_STYLESHEET.to_string(),
            ),
        ]),
        files: BTreeMap::new(),
    }
}

/// An edit to a generated document's sources, for the benchmarks: the
/// same edit for the instruction counts and the wall-clock times.
#[derive(Debug, Clone, Eq, PartialEq)]
pub struct Edit {
    /// The file, relative to the project's root.
    pub path: String,
    /// The bytes it replaces.
    pub range: std::ops::Range<usize>,
    /// What it puts in their place.
    pub with: &'static str,
}

impl Edit {
    /// A one-word edit: "The", the first word of the first paragraph that
    /// starts after the middle of `main.fol`, becomes "This", so that its
    /// paragraph and the pages after it may reflow.
    pub fn word(project: &Project) -> Self {
        let text = &project.sources["main.fol"];
        let middle = text.ceil_char_boundary(text.len() / 2);
        let start = text[middle..]
            .find("\n\nThe ")
            .map(|i| middle + i + 2)
            .expect("a paragraph after the middle");
        Self {
            path: "main.fol".into(),
            range: start..start + "The".len(),
            with: "This",
        }
    }

    /// A stylesheet edit (SPEC §14.1): the body's font size, 11pt, becomes
    /// 12pt, so that every page reflows.
    pub fn style(project: &Project) -> Self {
        let path = "styles/reference.fsty";
        let text = &project.sources[path];
        let rule = text.find("doc {").expect("a rule for the body");
        let start = rule
            + text[rule..]
                .find("font-size: 11pt")
                .expect("the body's font size")
            + "font-size: ".len();
        Self {
            path: path.into(),
            range: start..start + "11pt".len(),
            with: "12pt",
        }
    }
}

/// How many of `total` items fall on page `page` of `pages`, spread evenly.
fn share(total: usize, page: usize, pages: usize) -> usize {
    (page + 1) * total / pages - page * total / pages
}

/// A small deterministic random number generator (xorshift64*): the
/// document must be the same on every machine and in every version.
#[derive(Debug)]
struct Rng(u64);

impl Rng {
    fn next(&mut self) -> u64 {
        self.0 ^= self.0 >> 12;
        self.0 ^= self.0 << 25;
        self.0 ^= self.0 >> 27;
        self.0.wrapping_mul(0x2545_f491_4f6c_dd1d)
    }

    /// A number in `range`.
    fn range(&mut self, range: std::ops::Range<usize>) -> usize {
        range.start + (self.next() % (range.end - range.start) as u64) as usize
    }

    /// One of `items`.
    fn pick<'a>(&mut self, items: &[&'a str]) -> &'a str {
        items[self.range(0..items.len())]
    }
}

/// The symbols of equations.
const SYMBOLS: &[&str] = &[
    "a", "b", "c", "m", "v", "u", "t", "x", "y", "F", "E", "P", "k", "alpha", "omega", "theta",
    "lambda",
];

const NOUNS: &[&str] = &[
    "pendulum",
    "oscillator",
    "wave",
    "field",
    "charge",
    "current",
    "resistor",
    "capacitor",
    "photon",
    "electron",
    "nucleus",
    "spring",
    "trolley",
    "projectile",
    "satellite",
    "lens",
    "mirror",
    "gas",
    "piston",
    "conductor",
    "magnet",
    "coil",
    "frequency",
    "amplitude",
    "wavelength",
    "momentum",
    "energy",
    "force",
    "velocity",
    "acceleration",
    "displacement",
    "temperature",
    "pressure",
    "density",
    "potential",
    "resistance",
];

const VERBS: &[&str] = &[
    "depends on",
    "determines",
    "is proportional to",
    "changes",
    "reduces",
    "increases",
    "balances",
    "transfers energy to",
    "acts on",
    "measures",
    "limits",
    "follows from",
];

const ADJECTIVES: &[&str] = &[
    "uniform",
    "constant",
    "resultant",
    "horizontal",
    "vertical",
    "electric",
    "magnetic",
    "thermal",
    "kinetic",
    "internal",
    "terminal",
    "maximum",
    "effective",
    "ideal",
    "isolated",
    "transverse",
    "longitudinal",
    "stationary",
];

const CLAUSES: &[&str] = &[
    "when the system is in equilibrium",
    "as long as no external force acts",
    "provided that the temperature stays constant",
    "which can be checked by experiment",
    "within the uncertainty of the measurement",
    "for small displacements from equilibrium",
    "if air resistance is negligible",
    "throughout the motion",
];

/// Writes the document.
#[derive(Debug)]
struct Generator {
    rng: Rng,
    /// The answers' own generator, so that they leave the rest of the
    /// document as [`generate`] writes it.
    answer_rng: Rng,
    out: String,
    figure: usize,
    equation: usize,
    table: usize,
    footnote: usize,
    /// The footnotes that the next paragraphs are to hang.
    footnotes: usize,
    /// Whether every page ends with an answer that the exam variant hides.
    answers: bool,
}

impl Generator {
    fn new(answers: bool) -> Self {
        Self {
            rng: Rng(0x5eed_f011_0b00_00c5),
            answer_rng: Rng(0xa115_3e45_0b00_00c5),
            out: String::new(),
            figure: 0,
            equation: 0,
            table: 0,
            footnote: 0,
            footnotes: 0,
            answers,
        }
    }

    /// Writes the document and returns its markup.
    fn document(mut self, spec: &Spec) -> String {
        let _ = writeln!(
            self.out,
            "#doc(title: [Reference document], subject: \"{} pages, generated for benchmarks\")\n",
            spec.pages
        );
        let mut debt = 0;
        for page in 0..spec.pages {
            if page % 10 == 0 {
                self.heading(1);
            }
            self.heading(2);
            let figures = share(spec.figures, page, spec.pages);
            let equations = share(spec.equations, page, spec.pages);
            let tables = share(spec.tables, page, spec.pages);
            let footnotes = share(spec.footnotes, page, spec.pages);
            // The page's footnotes hang from its paragraphs.
            self.footnotes += footnotes;
            let rows: usize = (self.table + 1..=self.table + tables)
                .map(|n| table_rows(n) + 1)
                .sum();
            let mut items: Vec<u8> = [(b'f', figures), (b'e', equations), (b't', tables)]
                .into_iter()
                .flat_map(|(kind, n)| std::iter::repeat_n(kind, n))
                .collect();
            // Shuffle the page's items so their order varies.
            for i in (1..items.len()).rev() {
                let j = self.rng.range(0..i + 1);
                items.swap(i, j);
            }
            let displaced = figures * FIGURE_CHARS
                + equations * EQUATION_CHARS
                + tables * TABLE_CHARS
                + rows * TABLE_ROW_CHARS
                + footnotes * FOOTNOTE_CHARS
                + debt;
            // A page whose items take more than its share of text carries
            // the rest to the pages after it, so that a long table does not
            // lengthen the document.
            let mut budget = CHARS_PER_PAGE.saturating_sub(displaced).max(400);
            debt = (displaced + budget).saturating_sub(CHARS_PER_PAGE);
            // Split the running text into as many chunks as there are
            // items, plus one, and put an item after each chunk but the
            // last.
            let chunks = items.len() + 1;
            for k in 0..chunks {
                let share = budget / (chunks - k);
                budget -= share;
                self.text(share);
                if k == chunks / 2 && page % 3 == 1 {
                    self.heading(3);
                }
                match items.get(k) {
                    Some(b'f') => self.figure(),
                    Some(b'e') => self.equation(),
                    Some(b't') => self.table(),
                    _ => {}
                }
            }
            if self.answers {
                self.answer(page);
            }
        }
        // Notes that no paragraph took, so that the document has them all.
        while self.footnotes > 0 {
            let sentence = self.plain_sentence();
            let note = self.note();
            let _ = writeln!(self.out, "{sentence}{note}\n");
        }
        self.out
    }

    /// An answer to the page's questions, shown by every variant but the
    /// exam.
    fn answer(&mut self, page: usize) {
        std::mem::swap(&mut self.rng, &mut self.answer_rng);
        let sentences = [self.sentence(), self.sentence()];
        std::mem::swap(&mut self.rng, &mut self.answer_rng);
        let _ = writeln!(
            self.out,
            "#if variant != \"exam\" [\n  Answer {}: {}\n]\n",
            page + 1,
            sentences.join(" ")
        );
    }

    /// A heading of a level.
    fn heading(&mut self, level: usize) {
        let title = self.title();
        let _ = writeln!(self.out, "{} {title}\n", "=".repeat(level));
    }

    /// A heading's text.
    fn title(&mut self) -> String {
        let adjective = self.rng.pick(ADJECTIVES);
        let noun = self.rng.pick(NOUNS);
        let mut title = format!("The {adjective} {noun}");
        if self.rng.range(0..3) == 0 {
            let _ = write!(title, " and its {}", self.rng.pick(NOUNS));
        }
        title
    }

    /// A sentence of running text, with some emphasis.
    fn sentence(&mut self) -> String {
        let mut s = String::new();
        let adjective = self.rng.pick(ADJECTIVES);
        let noun = self.rng.pick(NOUNS);
        let verb = self.rng.pick(VERBS);
        let object = self.rng.pick(NOUNS);
        let _ = write!(s, "The {adjective} {noun} {verb} the ");
        match self.rng.range(0..8) {
            0 => {
                let _ = write!(s, "_{object}_");
            }
            1 => {
                let _ = write!(s, "*{object}*");
            }
            _ => s.push_str(object),
        }
        if self.rng.range(0..2) == 0 {
            let _ = write!(s, " {}", self.rng.pick(CLAUSES));
        }
        match self.rng.range(0..6) {
            0 => {
                let value = self.rng.range(1..999);
                let _ = write!(s, ", and its value is {}.{} units", value / 10, value % 10);
            }
            1 => {
                let [a, b] = [self.rng.pick(SYMBOLS), self.rng.pick(SYMBOLS)];
                let n = self.rng.range(2..10);
                let _ = write!(s, ", so that ${a} = {n} {b}^2$");
            }
            _ => {}
        }
        s.push('.');
        s
    }

    /// Paragraphs, and sometimes a list, of about `chars` characters.
    ///
    /// A paragraph takes a footnote while the page has one to place, and
    /// no list is written then, so the page holds its own notes. The
    /// notes do not count towards `chars`: [`FOOTNOTE_CHARS`] stands for
    /// them in the page's budget.
    fn text(&mut self, chars: usize) {
        let start = self.out.len();
        let mut notes = 0;
        while self.out.len() - start - notes < chars {
            // The list is drawn even while a note waits, so that the rest
            // of the document does not depend on where the notes fall.
            if self.rng.range(0..9) == 0 && self.footnotes == 0 {
                let marker = if self.rng.range(0..2) == 0 { "-" } else { "+" };
                for _ in 0..self.rng.range(2..5) {
                    let sentence = self.sentence();
                    let _ = writeln!(self.out, "{marker} {sentence}");
                }
                self.out.push('\n');
                continue;
            }
            let sentences = self.rng.range(3..7);
            let mut paragraph = Vec::with_capacity(sentences);
            for _ in 0..sentences {
                paragraph.push(self.sentence());
            }
            if self.footnotes > 0 {
                let note = self.note();
                notes += note.len();
                paragraph[0].push_str(&note);
            }
            let _ = writeln!(self.out, "{}\n", paragraph.join(" "));
        }
    }

    /// A figure with a caption. Its body is text until graphics land.
    fn figure(&mut self) {
        self.figure += 1;
        let mut body = Vec::new();
        for _ in 0..6 {
            body.push(self.sentence());
        }
        let noun = self.rng.pick(NOUNS);
        let class = match self.figure % 5 {
            1 => "(class: \"top\")",
            3 => "(class: \"bottom\")",
            _ => "",
        };
        let _ = writeln!(
            self.out,
            "#figure{class}[{}][Figure {}: the {noun} in its set-up]\n",
            body.join(" "),
            self.figure
        );
    }

    /// A footnote, to follow a sentence: a sentence or two, and every
    /// tenth note six, so that it may split across pages.
    fn note(&mut self) -> String {
        self.footnotes -= 1;
        self.footnote += 1;
        let n = if self.footnote % 10 == 0 {
            6
        } else {
            1 + self.footnote % 2
        };
        format!("#footnote[{}]", self.sentences(n, true))
    }

    /// A display equation, of one of a few shapes: a fraction, squares, a
    /// sum, an integral, a root.
    fn equation(&mut self) {
        self.equation += 1;
        let formula = self.formula();
        let _ = writeln!(self.out, "$ {formula} $\n");
    }

    /// A display equation's formula.
    fn formula(&mut self) -> String {
        let [a, b, c, d] = [
            self.rng.pick(SYMBOLS),
            self.rng.pick(SYMBOLS),
            self.rng.pick(SYMBOLS),
            self.rng.pick(SYMBOLS),
        ];
        let n = self.rng.range(2..10);
        match self.rng.range(0..5) {
            0 => format!("{a} = ({b} + {c}) / {n}"),
            1 => format!("{a}^2 = {b}^2 + {n} {c} {d}"),
            2 => format!("{a}({b}) = sum_(i=1)^{n} {c}_i {b}^i"),
            3 => format!("{a} = integral_0^{b} {c}({d}) dif {d}"),
            _ => format!("{a} = sqrt({b}^2 + {c}^2) / ({n} {d})"),
        }
    }

    /// A sentence of running text without inline formulas.
    fn plain_sentence(&mut self) -> String {
        loop {
            let sentence = self.sentence();
            if !sentence.contains('$') {
                return sentence;
            }
        }
    }

    /// `n` sentences of running text, without inline formulas if `plain`.
    fn sentences(&mut self, n: usize, plain: bool) -> String {
        let mut out = Vec::with_capacity(n);
        for _ in 0..n {
            out.push(if plain {
                self.plain_sentence()
            } else {
                self.sentence()
            });
        }
        out.join(" ")
    }

    /// Writes the question paper of [`generate_paper`] and returns its
    /// markup.
    fn paper(mut self, questions: usize) -> String {
        let _ = writeln!(
            self.out,
            "#doc(title: [Generated paper], subject: \"{questions} questions, generated for benchmarks\")\n"
        );
        self.out.push_str(
            "#element info(title: content = none) {\n  kind: block\n  body: blocks\n}\n\n",
        );
        self.out.push_str(
            "Answer *all* questions. The total mark for this paper is #exam.total-marks().\n\n",
        );
        for q in 1..=questions {
            if q % 5 == 1 {
                let section = char::from(b'A' + u8::try_from(q / 5 % 26).unwrap_or(0));
                let _ = writeln!(self.out, "= Section {section}\n");
            }
            self.question(q);
        }
        self.out
    }

    /// The `q`th question of the paper: a stem with a table, a display
    /// equation or an `info` block in turn, and two or three parts.
    fn question(&mut self, q: usize) {
        // Every other question gives its total, which its parts' marks
        // must make up (the lint `exam.marks-sum`): 2 + 2 + 1 + 1.
        if q.is_multiple_of(2) {
            self.out.push_str("#question(marks: 6)[\n");
        } else {
            self.out.push_str("#question[\n");
        }
        let stem = self.sentences(3, false);
        let _ = writeln!(self.out, "  {stem}");
        if q > 1 && q.is_multiple_of(4) {
            let _ = writeln!(self.out, "  Use your answer to @q:{}.", q - 1);
        }
        self.out.push('\n');
        match q % 4 {
            1 => {
                let noun = self.rng.pick(NOUNS);
                let _ = writeln!(
                    self.out,
                    "  The table gives the measurements of the {noun}.\n"
                );
                self.out.push_str("  ");
                self.grid_with("results", 4);
            }
            2 => {
                let formula = self.formula();
                let _ = writeln!(self.out, "  $ {formula} $\n");
            }
            3 => {
                let body = self.sentences(2, false);
                let _ = writeln!(self.out, "  #info(title: [Data])[{body}]\n");
            }
            _ => {}
        }
        // A calculation, answered on ruled lines with a formula.
        let [adjective, noun] = [self.rng.pick(ADJECTIVES), self.rng.pick(NOUNS)];
        let [a, b] = [self.rng.pick(SYMBOLS), self.rng.pick(SYMBOLS)];
        let n = self.rng.range(2..10);
        let _ = writeln!(
            self.out,
            "  #part(marks: 2)[\n    Calculate the {adjective} {noun}.\n    #answer(lines: {})[\n      ${a} = {n} {b}^2$ #mark(\"M1\") #mark(\"A1\")\n    ]\n  ]",
            3 + q % 3
        );
        // An explanation, answered in text in measured answer space.
        let [noun, verb] = [self.rng.pick(NOUNS), self.rng.pick(VERBS)];
        let answer = self.sentences(2, true);
        let note = self.plain_sentence();
        let _ = writeln!(
            self.out,
            "  #part(marks: 2)[\n    Explain why the {noun} {verb} it.\n    #answer[\n      {answer} #mark(\"B1\") #mark(\"B1\")\n      #markscheme-note[Accept: {note}]\n    ]\n  ]"
        );
        // Every other question: a part of two parts.
        if q.is_multiple_of(2) {
            let [one, two] = [self.plain_sentence(), self.plain_sentence()];
            let _ = writeln!(
                self.out,
                "  #part[\n    Consider the {}.\n\n    #part(marks: 1)[\n      State what it depends on.\n      #answer(lines: 2)[{one} #mark(\"B1\")]\n    ]\n    #part(marks: 1)[\n      State how it changes.\n      #answer(lines: 2)[{two} #mark(\"B1\")]\n    ]\n  ]",
                self.rng.pick(NOUNS)
            );
        }
        if q % 3 == 2 {
            let guidance = self.sentences(3, true);
            let _ = writeln!(self.out, "\n  #figure(class: \"examiner\")[{guidance}]");
        }
        let _ = writeln!(self.out, "] <q:{q}>\n");
    }

    /// A table: a caption, then a grid with a header row and
    /// [`table_rows`] data rows of a quantity's value and uncertainty.
    fn table(&mut self) {
        self.table += 1;
        let noun = self.rng.pick(NOUNS);
        let _ = writeln!(
            self.out,
            "Table {}: measurements of the {noun}.\n",
            self.table
        );
        let rows = table_rows(self.table);
        self.grid_with("results", rows);
    }

    /// A grid of class `class` with `rows` data rows under a header row: the run, a quantity,
    /// its value with a unit, and its uncertainty.
    fn grid_with(&mut self, class: &str, rows: usize) {
        let _ = writeln!(
            self.out,
            "#grid(class: \"{class}\", column-tracks: (auto, 1fr, auto, auto))["
        );
        self.out
            .push_str("  | Run | Quantity | Value | Uncertainty |\n  |---|\n");
        for run in 1..=rows {
            let adjective = self.rng.pick(ADJECTIVES);
            let noun = self.rng.pick(NOUNS);
            let value = self.rng.range(10..9999);
            let unit = self.rng.pick(&["m", "s", "kg", "N", "J", "W", "V", "Ω"]);
            let error = self.rng.range(1..50);
            let _ = writeln!(
                self.out,
                "  | {run} | the {adjective} {noun} | {}.{:02} {unit} | ±{}.{:02} {unit} |",
                value / 100,
                value % 100,
                error / 100,
                error % 100
            );
        }
        self.out.push_str("]\n\n");
    }
}

/// The data rows of the `n`th table, counted from 1: every fourth table
/// from the second is [`LONG_TABLE_ROWS`] long, the rest five to seven.
fn table_rows(n: usize) -> usize {
    if n % 4 == 2 {
        LONG_TABLE_ROWS
    } else {
        5 + n % 3
    }
}
