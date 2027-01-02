//! Formulas: what they are set with, and how they are collected.

use ecow::{EcoString, EcoVec};
use folio_component::{Abs, Location, Value};
use folio_syntax::Span;
use folio_text::Lang;

use crate::diag::{self, Diagnostic};
use crate::eval::{self, Element};
use crate::fonts::{BOLD, Request};
use crate::style::{ComputedStyle, Properties, StyledNode};

use super::Collector;
use super::role::is_builtin;

/// A formula of a build, as math layout reads it: an inline formula, which
/// stands in its paragraph as the objects of its chunks
/// ([`TextObject::math`](super::TextObject::math)), or a display, the content of its element's
/// block.
#[derive(Debug, Clone, Eq, PartialEq, Hash)]
pub struct TextMath {
    /// The formula.
    pub formula: folio_math::Formula,
    /// What its `math` element's computed style gives it: the font size,
    /// paint and leading it is set with. Only these, rather than the whole
    /// style, so that comparing a build's formulas across an edit is
    /// cheap.
    pub settings: MathSettings,
    /// The element.
    pub span: Span,
    /// The element instance.
    pub location: Location,
    /// Whether it is a display.
    pub display: bool,
    /// For a display that starts an element with a marker and no paragraph
    /// before it, such as a list item that holds only an equation: the
    /// paragraph of the markers, as an index into [`Text::paragraphs`](super::Text::paragraphs),
    /// which is in no block. Layout sets it beside the display, at its
    /// first line (SPEC §4.5, D-326-1).
    pub lead: Option<usize>,
}

impl TextMath {
    /// Whether it is an inline formula that its style or its LaTeX sets in
    /// display style (SPEC §8.2, D-1333-1).
    pub fn display_style(&self) -> bool {
        !self.display && (self.settings.display_style || self.formula.display_style())
    }
}

/// What a formula is set with, from its element's style.
#[derive(Debug, Clone, Eq, PartialEq, Hash)]
pub struct MathSettings {
    /// The font size: `font-size`.
    pub size: Abs,
    /// The paint of its glyphs and rules: `color`.
    pub fill: folio_component::Paint,
    /// The space between its lines: `leading`.
    pub leading: Abs,
    /// The families it may be set in, in order: `math-font`.
    pub families: EcoVec<EcoString>,
    /// How its vectors are set: the `math-style` of its part `vector`.
    pub vector: folio_math::layout::VectorStyle,
    /// How the numbers of its quantities are written: by its language and
    /// `decimal-marker`.
    pub number: folio_math::NumberFormat,
    /// Whether it is set in display style where it is inline:
    /// `math-display`.
    pub display_style: bool,
    /// Whether it is set in bold (SPEC §8.2, D-2056-1): by `math-weight`
    /// and the weight of its text.
    pub bold: bool,
    /// The language of its text, as a BCP 47 tag: what its speech is
    /// said in (`folio_math::speech`, #164).
    pub lang: EcoString,
}

/// The part of an inline formula an object character stands for.
#[derive(Debug, Copy, Clone, Eq, PartialEq, Hash)]
pub struct MathChunk {
    /// The formula, as an index into [`Text::maths`](super::Text::maths).
    pub formula: usize,
    /// Which of its chunks, between which a line may break
    /// ([`folio_math::layout::inline_chunks`]).
    pub chunk: usize,
}

impl Collector<'_> {
    /// Records the formula of a `math` element, and returns its index in
    /// [`Text::maths`](super::Text::maths); `None` for an element that is no formula.
    pub(super) fn formula(
        &mut self,
        element: &Element,
        node: &StyledNode,
        display: bool,
    ) -> Option<usize> {
        if !is_builtin(&element.name, "math") {
            return None;
        }
        let Some(eval::Value::Math(formula)) = element.field("tree") else {
            return None;
        };
        let lang = self.settings(&node.style, element.span).lang;
        let settings = math_settings(
            formula,
            &node.style,
            node.vector_style().map(|v| &v.style),
            &lang,
            self.props,
        );
        self.maths.push(TextMath {
            formula: formula.clone(),
            settings,
            span: element.span,
            location: node.location,
            display,
            lead: None,
        });
        self.check_display_style();
        Some(self.maths.len() - 1)
    }

    /// Warns, once per DOCX or PPTX build, of an inline formula in display
    /// style with limits below and above a sum: Word and PowerPoint set
    /// them beside it in a line (D-1333-3).
    fn check_display_style(&mut self) {
        let Some(math) = self.maths.last() else {
            return;
        };
        if self.laid_out || !math.display_style() || !math.formula.stacks_limits() {
            return;
        }
        let span = math.span;
        if self.reported.insert("math-display".into()) {
            diag::report(
                self.db,
                Diagnostic::warning(
                    span,
                    "Word and PowerPoint set the limits of a sum or product in a line beside its \
                     sign, so this formula and any others like it have them there",
                )
                .with_hint(
                    "write a display formula, `$ .. $`, where they must stand above and below",
                ),
            );
        }
    }
}

/// Whether `math-weight` sets `formula` bold or light, or `None` where it has
/// the weight of its text (SPEC §8.2, D-2056-1): `auto`, or `regular` on a
/// quantity alone, which is text.
pub fn math_weight(
    formula: &folio_math::Formula,
    style: &ComputedStyle,
    props: &Properties,
) -> Option<bool> {
    match style.value(props, crate::style::builtin(props, "math-weight")) {
        Some(Value::Keyword(k)) if k.as_str() == "bold" => Some(true),
        Some(Value::Keyword(k)) if k.as_str() == "regular" => {
            formula.lone_text_call().is_none().then_some(false)
        }
        _ => None,
    }
}

/// The formulas of `elements`, which are `math` elements of the build, as
/// MathML by their locations, with their numbers and vectors as the style of
/// each sets them, also where layout sets none of them, as in speaker notes
/// (SPEC §10.1). A formula that has no MathML is left out.
pub fn mathml_of(
    db: &dyn crate::db::Db,
    build: crate::db::Build<'_>,
    elements: &[&Element],
) -> std::collections::HashMap<Location, String> {
    use std::collections::HashMap;

    fn find<'a>(
        node: &'a StyledNode,
        wanted: &HashMap<Location, &Element>,
        out: &mut Vec<&'a StyledNode>,
    ) {
        if matches!(node.name, crate::style::NodeName::Element(_))
            && wanted.contains_key(&node.location)
        {
            out.push(node);
        }
        for child in &node.children {
            find(child, wanted, out);
        }
    }
    let wanted: HashMap<_, _> = elements.iter().map(|e| (e.location, *e)).collect();
    let mut nodes = Vec::new();
    // The slides' pages leave speaker notes out, but not the selected tree.
    let styled = crate::pipeline::select(db, build.base(db))
        .as_ref()
        .map(|s| &s.styled);
    if let Some(styled) = styled
        && !wanted.is_empty()
    {
        find(&styled.root, &wanted, &mut nodes);
    }
    let nodes: HashMap<_, _> = nodes.into_iter().map(|n| (n.location, n)).collect();
    let default = Lang::new(build.project(db).manifest(db).project.lang.v.as_str())
        .unwrap_or_else(Lang::english);
    let written = |(location, element): (_, &Element)| {
        let Some(eval::Value::Math(formula)) = element.field("tree") else {
            return None;
        };
        let display = element.kind == folio_component::ElementKind::Block;
        let mathml = match (styled, nodes.get(&location)) {
            (Some(styled), Some(node)) => {
                let props = &styled.properties;
                let lang = match node.style.value(props, props.builtin("lang")) {
                    Some(Value::Str(tag)) => Lang::new(tag),
                    _ => None,
                };
                let vector = node.vector_style().map(|v| &v.style);
                let lang = lang.unwrap_or(default.clone());
                let set = math_settings(formula, &node.style, vector, &lang, props);
                let mathml = formula.mathml(&set.number, set.vector, display)?;
                match !display && (set.display_style || formula.display_style()) {
                    true => mathml.in_display_style(),
                    false => mathml,
                }
            }
            _ => {
                let number = crate::locale::number_format(&default, None);
                formula.mathml(
                    &number,
                    folio_math::layout::VectorStyle::BoldUpright,
                    display,
                )?
            }
        };
        Some((location, mathml.to_xml()))
    };
    wanted.into_iter().filter_map(written).collect()
}

/// What `formula` is set with, from the computed style of its element.
/// `vector` is the style of its part `vector`, where its formula has
/// vectors, and `lang` the language of its text.
pub(crate) fn math_settings(
    formula: &folio_math::Formula,
    style: &ComputedStyle,
    vector: Option<&ComputedStyle>,
    lang: &Lang,
    props: &Properties,
) -> MathSettings {
    use folio_component::{Abs, Color, Paint};
    use folio_math::layout::VectorStyle;

    fn value<'a>(style: &'a ComputedStyle, props: &'a Properties, name: &str) -> Option<&'a Value> {
        style.value(props, crate::style::builtin(props, name))
    }
    fn length(style: &ComputedStyle, props: &Properties, name: &str) -> Abs {
        match value(style, props, name) {
            Some(Value::Length(abs)) => *abs,
            _ => Abs::zero(),
        }
    }
    let value = |style: &'_ ComputedStyle, name: &str| value(style, props, name).cloned();
    let fill = match value(style, "color") {
        Some(Value::Color(color)) => Paint::Solid(color),
        _ => Paint::Solid(Color::BLACK),
    };
    let families = match value(style, "math-font") {
        Some(Value::Array(list)) => list
            .iter()
            .filter_map(|v| match v {
                Value::Str(s) => Some(s.clone()),
                _ => None,
            })
            .collect(),
        Some(Value::Str(s)) => EcoVec::from([s]),
        _ => EcoVec::new(),
    };
    let vector = match vector.and_then(|v| value(v, "math-style")) {
        Some(Value::Keyword(k)) if k.as_str() == "bold-italic" => VectorStyle::BoldItalic,
        Some(Value::Keyword(k)) if k.as_str() == "arrow" => VectorStyle::Arrow,
        _ => VectorStyle::BoldUpright,
    };
    MathSettings {
        size: length(style, props, "font-size"),
        fill,
        leading: length(style, props, "leading"),
        families,
        vector,
        number: crate::locale::number_format(lang, value(style, "decimal-marker").as_ref()),
        display_style: matches!(
            value(style, "math-display"),
            Some(Value::Keyword(k)) if k.as_str() == "display"
        ),
        bold: math_weight(formula, style, props)
            .unwrap_or_else(|| Request::of(style, props).variant.weight >= BOLD),
        lang: lang.as_str().into(),
    }
}
