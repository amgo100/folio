//! Editing a deck's steps and live regions' samples (SPEC §10.1, §10.6,
//! §10.7, §12.4; #154): what an editor's step strip shows, and the edits
//! that move an element to another step or change a region's samples.
//!
//! - [`deck_steps`]: each slide of a build with its steps and its step
//!   controls in document order (SPEC §10.1): what kind each is, where its
//!   element is written, its steps, where its step specification is
//!   written (`on` of `#only`, `#uncover` and `#alert`, an element's
//!   `steps:`), and its effects (SPEC §10.2).
//! - [`set_steps`] and [`move_to`]: the change that writes a control's
//!   steps, or shifts them so that they start at another step (a step
//!   badge dragged to another step). Only a specification written as a
//!   string can be rewritten; a `#pause`, what follows one and a revealed
//!   item have none, and are moved by moving the pause in the source.
//! - [`samples`] and [`set_samples`]: the samples a live region's
//!   `samples:` field writes (SPEC §10.6), each a list of input names and
//!   values as written, and the change that writes others.
//!
//! As with style edits (`crate::style_edit`), the core answers each edit
//! with a change, the replacement of bytes of a file's text, and makes
//! nothing: the editor makes it as an `edit_source` transaction, so the
//! pages, the source pane and undo follow it. Effects are styling: an
//! editor sets them with `crate::style_edit::format_element` on the
//! control's element, or in a rule.

use std::fmt::{self, Display, Formatter, Write as _};
use std::ops::Range;

use ecow::EcoString;
use folio_core::pipeline::steps::{ControlKind, Effect, StepSet};
use folio_syntax::ast::AstNode;
use folio_syntax::{LinkedNode, SyntaxKind, ast};

use crate::diag::Files;
use crate::{Failed, Name, Target, World};

/// A place in a source: its project path and bytes.
#[derive(Debug, Clone, Eq, PartialEq, Hash)]
pub struct Place {
    /// The source's project path.
    pub path: EcoString,
    /// Its bytes.
    pub range: Range<usize>,
}

/// Where a control's step specification is written.
#[derive(Debug, Clone, Eq, PartialEq, Hash)]
pub struct Spec {
    /// The field: `on` or `steps`.
    pub field: &'static str,
    /// The bytes of its value, quotes included.
    pub range: Range<usize>,
    /// Its value as written.
    pub text: String,
}

/// A step control of a slide, as the step strip shows it.
#[derive(Debug, Clone, PartialEq)]
pub struct Control {
    /// Its kind, as SPEC §10.1 names it: `pause`, `paused`, `only`,
    /// `uncover`, `steps`, `alert` or `reveal`.
    pub kind: &'static str,
    /// Where its element is written, where it is a source's.
    pub place: Option<Place>,
    /// Its steps, in the step grammar (`2-`, `1,3-4`).
    pub steps: String,
    /// The first step it holds.
    pub first: u32,
    /// Where its step specification is written, where it is a string that
    /// [`set_steps`] can rewrite.
    pub spec: Option<Spec>,
    /// Its `entrance`, `exit` and `emphasis-effect`, as a stylesheet
    /// writes them (`wipe(from-left) 400ms`).
    pub entrance: Option<String>,
    /// See [`Self::entrance`].
    pub exit: Option<String>,
    /// See [`Self::entrance`].
    pub emphasis: Option<String>,
}

/// A slide and its steps.
#[derive(Debug, Clone, PartialEq)]
pub struct SlideSteps {
    /// Its index in the deck.
    pub index: usize,
    /// Where its `#slide` is written.
    pub place: Option<Place>,
    /// How many steps it has.
    pub steps: u32,
    /// Its `transition`, as a stylesheet writes it.
    pub transition: Option<String>,
    /// Its step controls, in document order.
    pub controls: Vec<Control>,
}

/// The replacement of bytes of a source that an edit makes.
#[derive(Debug, Clone, Eq, PartialEq, Hash)]
pub struct Change {
    /// The source's project path.
    pub path: EcoString,
    /// The bytes replaced.
    pub range: Range<usize>,
    /// What replaces them.
    pub text: String,
    /// What undo calls it.
    pub label: String,
}

/// Why a step or sample edit is refused.
#[derive(Debug, Clone, Eq, PartialEq)]
#[non_exhaustive]
pub enum StepEditError {
    /// No step control's element is written at the place.
    NoControl,
    /// The control has no specification written as a string: a pause,
    /// what follows one, a revealed item, or steps an expression gives.
    NotWritten(&'static str),
    /// The steps are not in the step grammar.
    BadSteps(String),
    /// No live region is written at the place.
    NoRegion,
    /// A sample's input name or value cannot be written.
    BadSample(String),
    /// The build could not be made.
    Failed(Failed),
}

impl Display for StepEditError {
    fn fmt(&self, f: &mut Formatter<'_>) -> fmt::Result {
        match self {
            Self::NoControl => f.write_str("no step control is written here"),
            Self::NotWritten(kind) => write!(
                f,
                "this {kind} has no steps written as a string: move it in the source, or give \
                 its element `steps:`"
            ),
            Self::BadSteps(text) => write!(
                f,
                "`{text}` is not a list of steps: write steps as `3`, `2-4`, `2-`, `-3` or \
                 `1,3-4`"
            ),
            Self::NoRegion => f.write_str("no live region is written here"),
            Self::BadSample(text) => write!(f, "`{text}` cannot be written in a sample"),
            Self::Failed(failed) => write!(f, "the build could not be made: {failed:?}"),
        }
    }
}

impl std::error::Error for StepEditError {}

impl From<Failed> for StepEditError {
    fn from(failed: Failed) -> Self {
        Self::Failed(failed)
    }
}

/// A value as a stylesheet writes it: `left`, `"x"`, `#c00`, `300ms`,
/// `color(#c00)`.
fn value_text(value: &folio_component::Value) -> String {
    use folio_component::Value;
    let number = |n: f64| n.to_string();
    match value {
        Value::None => "none".into(),
        Value::Auto => "auto".into(),
        Value::Bool(b) => b.to_string(),
        Value::Int(n) => n.to_string(),
        Value::Number(n) => number(n.get()),
        Value::Str(text) => format!("{text:?}"),
        Value::Keyword(name) => name.as_str().to_owned(),
        Value::Length(abs) => format!("{}pt", number(abs.get())),
        Value::Em(em) => format!("{}em", number(em.get())),
        Value::Ratio(ratio) => format!("{}%", number(ratio.get() * 100.0)),
        Value::Color(c) if c.a == 255 => format!("#{:02x}{:02x}{:02x}", c.r, c.g, c.b),
        Value::Color(c) => format!("#{:02x}{:02x}{:02x}{:02x}", c.r, c.g, c.b, c.a),
        Value::Duration(d) => duration_text(d.get()),
        Value::Angle(a) => format!("{}deg", number(a.get())),
        Value::Fraction(f) => format!("{}fr", number(f.get())),
        Value::Call(name, args) => format!(
            "{}({})",
            name.as_str(),
            args.iter().map(value_text).collect::<Vec<_>>().join(", ")
        ),
        Value::Array(items) => format!(
            "({})",
            items.iter().map(value_text).collect::<Vec<_>>().join(", ")
        ),
        Value::Dict(pairs) => format!(
            "({})",
            pairs
                .iter()
                .map(|(k, v)| format!("{}: {}", k.as_str(), value_text(v)))
                .collect::<Vec<_>>()
                .join(", ")
        ),
        other => format!("{other:?}"),
    }
}

/// A duration in seconds as a stylesheet writes it: `300ms`, `1.5s`.
fn duration_text(seconds: f64) -> String {
    let ms = seconds * 1000.0;
    if ms.fract() == 0.0 {
        format!("{ms}ms")
    } else {
        format!("{seconds}s")
    }
}

/// An effect as a stylesheet writes it: `wipe(from-left) 400ms`.
fn effect_text(effect: &Effect) -> String {
    let mut out = String::from(effect.name.as_str());
    if !effect.args.is_empty() {
        let args: Vec<String> = effect.args.iter().map(value_text).collect();
        let _ = write!(out, "({})", args.join(", "));
    }
    if let Some(duration) = effect.duration {
        let _ = write!(out, " {}", duration_text(duration.get()));
    }
    out
}

/// Where a span is written.
fn place_of(world: &World, span: folio_syntax::Span) -> Option<Place> {
    let id = span.id()?;
    let path = Files::path(world, id)?;
    let source = world.source(&path)?;
    let range = source.find(span)?.range();
    Some(Place { path, range })
}

fn kind_name(kind: ControlKind) -> &'static str {
    match kind {
        ControlKind::Pause => "pause",
        ControlKind::Paused => "paused",
        ControlKind::Only => "only",
        ControlKind::Uncover => "uncover",
        ControlKind::Steps => "steps",
        ControlKind::Alert => "alert",
        ControlKind::Reveal => "reveal",
        // Kinds added later have no name the strip knows.
        #[allow(unreachable_patterns)]
        _ => "control",
    }
}

/// Where a control's specification is written: the `on` field of a
/// control element, the `steps:` field of another, as a string literal.
fn spec_of(
    world: &World,
    target: Target,
    variant: Option<&Name>,
    kind: ControlKind,
    place: &Place,
) -> Result<Option<Spec>, Failed> {
    let field = match kind {
        ControlKind::Only | ControlKind::Uncover | ControlKind::Alert => "on",
        ControlKind::Steps => "steps",
        _ => return Ok(None),
    };
    let Some(found) =
        crate::inspect::inspect(world, target, variant, &place.path, place.range.clone())?
    else {
        return Ok(None);
    };
    Ok(found
        .fields
        .iter()
        .find(|f| f.name == field)
        .and_then(|f| f.written.as_ref())
        .filter(|w| w.text.starts_with('"') && w.text.ends_with('"') && w.text.len() >= 2)
        // Steps by the pause counter (`+`, `.`) follow the controls before
        // them; writing them as numbers would stop the counter there, so
        // they are left to the source.
        .filter(|w| !w.text.contains(['+', '.', '\\']))
        .map(|w| Spec {
            field,
            range: w.range.clone(),
            text: w.text.clone(),
        }))
}

/// Each slide of a build with its steps and step controls, or `None` for a
/// build without slides.
pub fn deck_steps(
    world: &World,
    target: Target,
    variant: Option<&Name>,
) -> Result<Option<Vec<SlideSteps>>, Failed> {
    let Some(slides) = crate::slides(world, target, variant)? else {
        return Ok(None);
    };
    let mut out = Vec::new();
    for (index, slide) in slides.slides.iter().enumerate() {
        let mut controls = Vec::new();
        for control in &slide.controls {
            let place = place_of(world, control.span);
            let spec = match &place {
                Some(place) => spec_of(world, target, variant, control.kind, place)?,
                None => None,
            };
            controls.push(Control {
                kind: kind_name(control.kind),
                place,
                steps: control.steps.to_string(),
                first: control.steps.lowest(),
                spec,
                entrance: control.effects.entrance.as_ref().map(effect_text),
                exit: control.effects.exit.as_ref().map(effect_text),
                emphasis: control.effects.emphasis.as_ref().map(effect_text),
            });
        }
        out.push(SlideSteps {
            index,
            place: place_of(world, slide.span),
            steps: slide.steps,
            transition: slide.transition.as_ref().map(effect_text),
            controls,
        });
    }
    Ok(Some(out))
}

/// The ranges of a list of steps in the step grammar (SPEC §10.1), each its
/// first and last step: `3`, `2-4`, `2-`, `-3`, `1,3-4`.
pub fn parse_steps(text: &str) -> Option<Vec<(u32, Option<u32>)>> {
    let number = |s: &str| -> Option<u32> {
        (!s.is_empty() && s.bytes().all(|b| b.is_ascii_digit()))
            .then(|| s.parse().ok())
            .flatten()
            .filter(|&n| n >= 1)
    };
    let mut ranges = Vec::new();
    for part in text.trim().split(',') {
        let part = part.trim();
        let range = match part.split_once('-') {
            None => {
                let n = number(part)?;
                (n, Some(n))
            }
            Some(("", to)) => (1, Some(number(to)?)),
            Some((from, "")) => (number(from)?, None),
            Some((from, to)) => {
                let (from, to) = (number(from)?, number(to)?);
                if to < from {
                    return None;
                }
                (from, Some(to))
            }
        };
        ranges.push(range);
    }
    Some(ranges)
}

/// A range from a call's `#`, as the call's own place, which starts after
/// it.
fn after_hash(world: &World, path: &str, range: Range<usize>) -> Range<usize> {
    let hashed = world
        .source(path)
        .is_some_and(|source| source.text().as_bytes().get(range.start) == Some(&b'#'));
    if hashed && range.end > range.start + 1 {
        range.start + 1..range.end
    } else {
        range
    }
}

/// The control written at `range` of the source at `path`: the one whose
/// element's place holds it most tightly.
fn control_at(
    world: &World,
    target: Target,
    variant: Option<&Name>,
    path: &str,
    range: &Range<usize>,
) -> Result<Control, StepEditError> {
    let slides = deck_steps(world, target, variant)?.ok_or(StepEditError::NoControl)?;
    let range = after_hash(world, path, range.clone());
    slides
        .into_iter()
        .flat_map(|slide| slide.controls)
        .filter(|c| {
            c.place.as_ref().is_some_and(|p| {
                p.path == path && p.range.start <= range.start && range.end <= p.range.end
            })
        })
        // The tightest; of an element's controls at one place (what follows
        // a pause and the element's own), the one with written steps.
        .min_by_key(|c| {
            (
                c.place.as_ref().map_or(usize::MAX, |p| p.range.len()),
                c.spec.is_none(),
            )
        })
        .ok_or(StepEditError::NoControl)
}

/// The change that writes `steps` as the steps of the control whose element
/// is written at `range` of the source at `path`.
pub fn set_steps(
    world: &World,
    target: Target,
    variant: Option<&Name>,
    path: &str,
    range: Range<usize>,
    steps: &str,
) -> Result<Change, StepEditError> {
    let steps = steps.trim();
    if parse_steps(steps).is_none() {
        return Err(StepEditError::BadSteps(steps.to_owned()));
    }
    let control = control_at(world, target, variant, path, &range)?;
    let spec = control
        .spec
        .ok_or(StepEditError::NotWritten(control.kind))?;
    Ok(Change {
        path: path.into(),
        range: spec.range,
        text: format!("\"{steps}\""),
        label: format!("Steps {steps}"),
    })
}

/// The change that shifts the steps of the control whose element is
/// written at `range` of the source at `path` so that they start at step
/// `to`, keeping their shape: `2-` dragged to 3 is `3-`, `2-4` is `3-5`.
pub fn move_to(
    world: &World,
    target: Target,
    variant: Option<&Name>,
    path: &str,
    range: Range<usize>,
    to: u32,
) -> Result<Change, StepEditError> {
    let control = control_at(world, target, variant, path, &range)?;
    let spec = control
        .spec
        .as_ref()
        .ok_or(StepEditError::NotWritten(control.kind))?;
    let ranges = parse_steps(&control.steps)
        .ok_or_else(|| StepEditError::BadSteps(control.steps.clone()))?;
    let to = to.max(1);
    let shift = |n: u32| -> u32 {
        let moved = i64::from(n) + i64::from(to) - i64::from(control.first);
        u32::try_from(moved.max(1)).unwrap_or(u32::MAX)
    };
    let moved = StepSet {
        ranges: ranges
            .iter()
            .map(|&(from, last)| (shift(from), last.map(shift)))
            .collect(),
    };
    let text = moved.to_string();
    Ok(Change {
        path: path.into(),
        range: spec.range.clone(),
        text: format!("\"{text}\""),
        label: format!("Move to step {to}"),
    })
}

/// A sample of a live region: each input it names with its value as
/// written.
pub type Sample = Vec<(EcoString, String)>;

/// The `samples:` value of the live region written at `range` of the
/// source at `path`: where it is written, if it is, and its samples.
#[derive(Debug, Clone, PartialEq)]
pub struct Samples {
    /// Where the region's element is written.
    pub region: Place,
    /// The bytes of its `samples:` value, where one is written.
    pub written: Option<Range<usize>>,
    /// The samples, where the value is an array of dictionaries written as
    /// literals; `None` where it is something else, such as a variable.
    pub samples: Option<Vec<Sample>>,
    /// The names of the inputs the region's function takes, in order.
    pub params: Vec<EcoString>,
    /// Where the region's arguments close, so that a `samples:` field can be
    /// added before them.
    insert_at: Option<usize>,
    /// The bytes of the whole `samples: ..` argument.
    named: Option<Range<usize>>,
}

/// The node of `root` at exactly `range`, of a kind.
fn node_at<'a>(
    node: &LinkedNode<'a>,
    range: &Range<usize>,
    kind: SyntaxKind,
) -> Option<LinkedNode<'a>> {
    if node.range() == *range && node.kind() == kind {
        return Some(node.clone());
    }
    node.children()
        .filter(|c| c.range().start <= range.start && range.end <= c.range().end)
        .find_map(|c| node_at(&c, range, kind))
}

/// The samples of the live region written at `range` of the source at
/// `path`.
pub fn samples(
    world: &World,
    target: Target,
    variant: Option<&Name>,
    path: &str,
    range: Range<usize>,
) -> Result<Samples, StepEditError> {
    let range = after_hash(world, path, range);
    let found = crate::inspect::inspect(world, target, variant, path, range)?
        .filter(|f| f.element.name.namespace.is_none() && f.element.name.name.as_str() == "live")
        .ok_or(StepEditError::NoRegion)?;
    let source = world.source(path).ok_or(StepEditError::NoRegion)?;
    let text = source.text();
    let root = LinkedNode::new(source.root());
    let region = Place {
        path: path.into(),
        range: found.element.range.clone(),
    };
    let call = node_at(&root, &found.element.range, SyntaxKind::FuncCall).or_else(|| {
        // The `#` before a call: the call itself starts a byte later.
        let inner = found.element.range.start + 1..found.element.range.end;
        node_at(&root, &inner, SyntaxKind::FuncCall)
    });
    let args = call
        .as_ref()
        .and_then(|c| c.children().find(|c| c.kind() == SyntaxKind::Args));
    // The function's parameters: the closure among the arguments.
    let mut params = Vec::new();
    let mut insert_at = None;
    let mut named = None;
    if let Some(args) = &args {
        for child in args.children() {
            if child.kind() == SyntaxKind::RightParen {
                insert_at = Some(child.range().start);
            }
            if let Some(arg) = child.cast::<ast::Named<'_>>()
                && arg.name().as_str() == "samples"
            {
                named = Some(child.range());
            }
            if let Some(closure) = child.cast::<ast::Closure<'_>>() {
                for param in closure.params().children() {
                    if let ast::Param::Pos(ast::Pattern::Normal(ast::Expr::Ident(ident))) = param {
                        params.push(EcoString::from(ident.as_str()));
                    }
                }
            }
        }
    }
    let written = found
        .fields
        .iter()
        .find(|f| f.name == "samples")
        .and_then(|f| f.written.as_ref())
        .map(|w| w.range.clone());
    let samples = written.as_ref().and_then(|range| {
        let array = node_at(&root, range, SyntaxKind::Array)?;
        let mut out = Vec::new();
        for item in array.children() {
            match item.kind() {
                SyntaxKind::Dict => {
                    let mut sample = Vec::new();
                    for pair in item.children() {
                        match pair.kind() {
                            SyntaxKind::Named => {}
                            kind if kind.is_trivia()
                                || matches!(
                                    kind,
                                    SyntaxKind::LeftParen
                                        | SyntaxKind::RightParen
                                        | SyntaxKind::Comma
                                        | SyntaxKind::Colon
                                ) =>
                            {
                                continue;
                            }
                            // A spread or a keyed pair: not offered, so
                            // that writing the samples cannot lose it.
                            _ => return None,
                        }
                        let named = pair.cast::<ast::Named<'_>>()?;
                        let value = pair.find(named.expr().span())?;
                        sample.push((
                            EcoString::from(named.name().as_str()),
                            text.get(value.range())?.to_owned(),
                        ));
                    }
                    out.push(sample);
                }
                // An empty dictionary is written `(:)`.
                kind if kind.is_trivia()
                    || matches!(
                        kind,
                        SyntaxKind::LeftParen | SyntaxKind::RightParen | SyntaxKind::Comma
                    ) => {}
                _ => return None,
            }
        }
        Some(out)
    });
    Ok(Samples {
        region,
        written,
        samples,
        params,
        insert_at,
        named,
    })
}

/// Whether a value can be written in a sample as it is: a number, with
/// an optional sign, a string without quotes or escapes inside, `true`,
/// `false` or `none`.
fn writable(value: &str) -> bool {
    let value = value.trim();
    let number = value.strip_prefix('-').unwrap_or(value);
    matches!(value, "true" | "false" | "none")
        || (!number.is_empty()
            && number.bytes().all(|b| b.is_ascii_digit() || b == b'.')
            && number.bytes().filter(|&b| b == b'.').count() <= 1
            && number.bytes().next().is_some_and(|b| b.is_ascii_digit()))
        || (value.len() >= 2
            && value.starts_with('"')
            && value.ends_with('"')
            && !value[1..value.len() - 1].contains(['"', '\\']))
}

/// The change that writes `samples` as the `samples:` of the live region
/// written at `range` of the source at `path`, each sample's inputs named
/// by the region's parameters and their values numbers, strings or
/// booleans. An empty list takes the field away.
pub fn set_samples(
    world: &World,
    target: Target,
    variant: Option<&Name>,
    path: &str,
    range: Range<usize>,
    samples: &[Sample],
) -> Result<Change, StepEditError> {
    let found = self::samples(world, target, variant, path, range)?;
    for sample in samples {
        for (name, value) in sample {
            if !found.params.iter().any(|p| p == name) {
                return Err(StepEditError::BadSample(name.to_string()));
            }
            if !writable(value) {
                return Err(StepEditError::BadSample(value.clone()));
            }
        }
    }
    let written: Vec<String> = samples
        .iter()
        .map(|sample| {
            if sample.is_empty() {
                return "(:)".to_owned();
            }
            let pairs: Vec<String> = sample
                .iter()
                .map(|(name, value)| format!("{name}: {}", value.trim()))
                .collect();
            format!("({})", pairs.join(", "))
        })
        .collect();
    // A one-item array keeps its trailing comma.
    let array = match written.len() {
        1 => format!("({},)", written[0]),
        _ => format!("({})", written.join(", ")),
    };
    let label = "Set samples".to_owned();
    match (&found.written, samples.is_empty()) {
        (Some(range), false) => Ok(Change {
            path: path.into(),
            range: range.clone(),
            text: array,
            label,
        }),
        (Some(_), true) => {
            // The field and the comma after it, or before it.
            let source = world.source(path).ok_or(StepEditError::NoRegion)?;
            let text = source.text();
            let named = found.named.clone().ok_or(StepEditError::NoRegion)?;
            let (mut start, mut end) = (named.start, named.end);
            let rest = &text[end..];
            if rest.trim_start().starts_with(',') {
                end += rest.len() - rest.trim_start().len() + 1;
                end += text[end..].len() - text[end..].trim_start_matches([' ', '\t']).len();
            } else {
                let before = text[..start].trim_end();
                if before.ends_with(',') {
                    start = before.len() - 1;
                }
            }
            Ok(Change {
                path: path.into(),
                range: start..end,
                text: String::new(),
                label: "Remove samples".to_owned(),
            })
        }
        (None, true) => Err(StepEditError::BadSample(String::new())),
        (None, false) => {
            let at = found.insert_at.ok_or(StepEditError::NoRegion)?;
            let source = world.source(path).ok_or(StepEditError::NoRegion)?;
            let before = source.text()[..at].trim_end();
            // After the arguments' trailing comma, or as the only argument.
            let (at, text) = if before.ends_with(',') {
                (before.len(), format!(" samples: {array}"))
            } else if before.ends_with('(') {
                (before.len(), format!("samples: {array}"))
            } else {
                (at, format!(", samples: {array}"))
            };
            Ok(Change {
                path: path.into(),
                range: at..at,
                text,
                label,
            })
        }
    }
}
