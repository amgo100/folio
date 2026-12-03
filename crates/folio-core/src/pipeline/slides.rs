//! Slides (SPEC §10.1, §11.3): what the stylesheets say of slides, which
//! the style stage compiles ([`SlideSheet`]), and the slides the Sequence
//! stage splits a build's selected tree into ([`Slides`]).
//!
//! The Sequence stage ([`super::sequence()`]) reads the computed
//! `slide-break` of the `doc` element: a list of selectors, `slide` by
//! default, or `none`. Each block of the selected tree that one of them
//! matches starts a slide, and the blocks before the first such block, if
//! there are any, make a slide of their own. A `#slide[..]` element is a
//! block like any other: it starts a slide where `slide-break` names it, as
//! its initial value does, and the blocks after it start the next one.
//! A build in which nothing starts a slide is not sequenced: its tree
//! passes on unchanged, as a document of pages.
//!
//! Sequence runs after Select, so content a variant does not show is never
//! part of a slide. Each slide records the locations of its title, its
//! pictures and its speaker notes, by their computed `slide-role`, and
//! its computed `slide-layout`, for the targets that map slides to their
//! own structure (PPTX, §11.3; handouts, §10.4).
//!
//! For the fixed-layout targets a slide is pages of a slide master
//! (§7.1): Sequence gives every block of a slide a named page master of
//! the slide's layout ([`master_name`]), whose page is the master's
//! `slide-size` and whose body is the layout's areas
//! ([`crate::style::slide_masters`]). Consecutive slides take masters of
//! alternate names, so that the page builder starts a page where each
//! slide starts, as it does wherever the master changes (D-77-2). Speaker
//! notes are left out of the slides' pages.

use std::collections::{BTreeMap, HashMap, HashSet};

use ecow::{EcoString, EcoVec, eco_format};
use folio_component::{Abs, ElementKind, Location, Name, Point, QualifiedName, Rect, Scalar, Size};
use folio_syntax::{Span, SyntaxNode};

use super::steps::{ControlKind, Counter, Effect, Effects, StepControl};
use crate::db::{Build, Db, Project};
use crate::diag::{self, Diagnostic};
use crate::eval::Element;
use crate::project::ProjectPath;
use crate::style::{
    Child, Compound, Decl, Needs, NodeName, Restyler, Role, Selector, Styled, StyledNode,
    plain_view, slide_masters,
};

/// What a build's stylesheets say of slides (SPEC §11.3): the selectors
/// `slide-break` names, compiled, and the slide masters and layouts.
#[derive(Debug, Clone, Default, Eq, PartialEq, Hash)]
pub struct SlideSheet {
    /// The selectors that values of `slide-break` hold, compiled, by the
    /// text of each as the computed value holds it: `heading[level=2]`,
    /// `slide`.
    pub breaks: BTreeMap<EcoString, Selector>,
    /// The slide masters, in cascade order.
    pub masters: EcoVec<SlideMaster>,
    /// The slide layouts, in cascade order.
    pub layouts: EcoVec<SlideLayout>,
}

impl SlideSheet {
    /// The slide master of the build's slides: the last one the
    /// stylesheets define in cascade order, as a later rule wins over an
    /// earlier one. `None` where they define none.
    pub fn master(&self) -> Option<&SlideMaster> {
        self.masters.last()
    }

    /// The layout of a name: the last one the stylesheets define of that
    /// name.
    pub fn layout(&self, name: &str) -> Option<&SlideLayout> {
        self.layouts.iter().rev().find(|l| l.name == name)
    }

    /// The layout a slide without `slide-layout` takes: the first one the
    /// stylesheets define.
    pub fn default_layout(&self) -> Option<&SlideLayout> {
        self.layouts.first()
    }
}

/// A slide master (SPEC §11.3): `slide-master "Akademeia" { .. }`.
#[derive(Debug, Clone, Eq, PartialEq, Hash)]
pub struct SlideMaster {
    /// Its name.
    pub name: EcoString,
    /// The master in its stylesheet.
    pub span: Span,
    /// The size of its slides: `slide-size`, or [`DEFAULT_SLIDE_SIZE`].
    pub size: Size,
    /// The `slide-size` declaration that set [`SlideMaster::size`], if one
    /// did.
    pub sized: Option<Span>,
    /// The PowerPoint template whose master, layouts and theme a PPTX build
    /// writes its slides on (SPEC §11.3, D-903-1): `pptx-template`.
    pub template: Option<PptxTemplate>,
    /// Its declarations for the slide itself, other than `slide-size`:
    /// page properties, which the pages of its slides take, and the others,
    /// which the Office writer reads (`background`).
    pub declarations: EcoVec<Decl>,
    /// Its placeholders: `title { .. }`, `body { .. }`, `footer { .. }`.
    pub placeholders: EcoVec<Placeholder>,
}

impl SlideMaster {
    /// Its placeholder of a name, if it has one.
    pub fn placeholder(&self, name: &str) -> Option<&Placeholder> {
        self.placeholders
            .iter()
            .rev()
            .find(|p| p.name.as_str() == name)
    }
}

/// The PowerPoint template a slide master names: `pptx-template:
/// "school.potx"`.
#[derive(Debug, Clone, Eq, PartialEq, Hash)]
pub struct PptxTemplate {
    /// The file, resolved against the stylesheet that names it.
    pub path: ProjectPath,
    /// The declaration.
    pub span: Span,
}

/// A placeholder rule of a slide master: `title { font-size: 32pt; }`.
#[derive(Debug, Clone, Eq, PartialEq, Hash)]
pub struct Placeholder {
    /// The placeholder: `title`, `body`, `footer`.
    pub name: Name,
    /// The rule in its stylesheet.
    pub rule: SyntaxNode,
    /// Its declarations, compiled: those of `title` and `body`, whose text
    /// styles the slides' titles and their other content. Those of other
    /// placeholders are not compiled: the Office writer reads them from
    /// the rule.
    pub declarations: EcoVec<Decl>,
}

/// A slide layout (SPEC §11.3): `slide-layout "Title and Content" { title:
/// area(5%, 5%, 90%, 15%); body: area(5%, 22%, 90%, 70%); }`.
#[derive(Debug, Clone, Eq, PartialEq, Hash)]
pub struct SlideLayout {
    /// Its name.
    pub name: EcoString,
    /// The layout in its stylesheet.
    pub span: Span,
    /// Its areas, in source order.
    pub areas: EcoVec<Area>,
}

impl SlideLayout {
    /// The area of the slide whose content fixed-layout targets set: the
    /// smallest rectangle that holds every area, in which the title flows
    /// first and the body after it. `None` for a layout with no area.
    pub fn content(&self, size: Size) -> Option<Rect> {
        let first = self.areas.first()?;
        let (mut x0, mut y0) = (first.x.get(), first.y.get());
        let (mut x1, mut y1) = (x0 + first.width.get(), y0 + first.height.get());
        for area in &self.areas[1..] {
            x0 = x0.min(area.x.get());
            y0 = y0.min(area.y.get());
            x1 = x1.max(area.x.get() + area.width.get());
            y1 = y1.max(area.y.get() + area.height.get());
        }
        Some(Rect::new(
            Point::new(size.width * x0, size.height * y0),
            Size::new(size.width * (x1 - x0), size.height * (y1 - y0)),
        ))
    }
}

/// An area of a slide layout: `title: area(5%, 5%, 90%, 15%)`, its left
/// edge, top edge, width and height as fractions of the slide's width and
/// height.
#[derive(Debug, Clone, Eq, PartialEq, Hash)]
pub struct Area {
    /// The placeholder it is for: `title`, `body`.
    pub name: Name,
    /// The declaration in its stylesheet.
    pub span: Span,
    /// The left edge, from the slide's left.
    pub x: Scalar,
    /// The top edge, from the slide's top.
    pub y: Scalar,
    /// The width.
    pub width: Scalar,
    /// The height.
    pub height: Scalar,
}

/// The size of a slide whose master sets no `slide-size`, or of a build
/// with no slide master: 16:9, as `slide-size: 16:9` gives it.
pub const DEFAULT_SLIDE_SIZE: Size = Size::new(Abs::inches(40.0 / 3.0), SLIDE_HEIGHT);

/// The height of a slide whose `slide-size` is a ratio: 7.5 inches, as
/// PowerPoint makes its 16:9 and 4:3 slides.
pub const SLIDE_HEIGHT: Abs = Abs::inches(7.5);

/// The fraction of a slide's width and height that its body keeps from
/// each edge when no layout gives its areas.
pub const DEFAULT_INSET: f64 = 0.05;

/// The size of a slide that `slide-size` gives: a ratio (`16:9`), 7.5
/// inches high, or a width and a height (`254mm 142.875mm`).
pub fn slide_size(value: &folio_component::Value) -> Result<Size, EcoString> {
    use folio_component::Value;
    let number = |v: &Value| match v {
        Value::Number(n) => Some(n.get()),
        Value::Int(n) => Some(*n as f64),
        _ => None,
    };
    if let Value::Array(items) = value
        && let [a, b] = items.as_slice()
    {
        if let (Some(a), Some(b)) = (number(a), number(b))
            && a > 0.0
            && b > 0.0
            && a.is_finite()
            && b.is_finite()
        {
            return Ok(Size::new(SLIDE_HEIGHT * (a / b), SLIDE_HEIGHT));
        }
        if let (Value::Length(w), Value::Length(h)) = (a, b)
            && *w > Abs::zero()
            && *h > Abs::zero()
        {
            return Ok(Size::new(*w, *h));
        }
    }
    Err("`slide-size` takes a ratio, such as `16:9` or `4:3`, or a width and a height".into())
}

/// The size of a slide that `slide-size` gives ([`slide_size`]), checked
/// against PDF's limits on a page's sides, 3pt to 14,400pt, as
/// `page-size` is (SPEC §7.1).
pub fn checked_slide_size(value: &folio_component::Value) -> Result<Size, EcoString> {
    let size = slide_size(value)?;
    let (min, max) = (Abs::pt(3.0), Abs::pt(14_400.0));
    let fits = |side: Abs| side >= min && side <= max;
    if fits(size.width) && fits(size.height) {
        Ok(size)
    } else {
        Err(eco_format!(
            "a slide of {:.0}pt by {:.0}pt is outside PDF's limits of 3pt to 14,400pt a side",
            size.width.to_pt(),
            size.height.to_pt()
        ))
    }
}

/// The slides of a build (SPEC §10.1, §11.3), in document order.
#[derive(Debug, Clone, Eq, PartialEq, Hash)]
pub struct Slides {
    /// The slide master the slides are pages of: its name, or `None` for
    /// the default slide master of a build whose stylesheets define none.
    pub master: Option<EcoString>,
    /// The size of every slide.
    pub size: Size,
    /// The slides.
    pub slides: EcoVec<Slide>,
}

/// A slide: the blocks from one that starts a slide up to the next.
#[derive(Debug, Clone, Eq, PartialEq, Hash)]
pub struct Slide {
    /// The block that starts it: a `#slide` element, a block that
    /// `slide-break` matches, or the first block of the document.
    pub start: Location,
    /// That block in its source.
    pub span: Span,
    /// Whether it is a `#slide` element, whose content is the slide's.
    pub element: bool,
    /// The blocks the slide holds at the top: those of the tree whose
    /// every block is on this slide, in document order. A block on several
    /// slides is not one of them; its blocks are.
    pub blocks: EcoVec<Location>,
    /// The layout it asks for: the first `slide-layout` of its elements, in
    /// document order, if any.
    pub layout: Option<EcoString>,
    /// Its title: the first of its elements whose `slide-role` is `title`.
    pub title: Option<Location>,
    /// Its elements whose `slide-role` is `picture`.
    pub pictures: EcoVec<Location>,
    /// Its speaker notes: its elements whose `slide-role` is `notes`, which
    /// its pages leave out.
    pub notes: EcoVec<Location>,
    /// How many steps it has (§10.1): the highest step its controls name,
    /// and at least 1.
    pub steps: u32,
    /// Its step controls, in document order ([`super::steps`]).
    pub controls: EcoVec<StepControl>,
    /// How it is entered (SPEC §10.2): the computed `transition` of the
    /// block that starts it.
    pub transition: Option<Effect>,
}

/// The name of the page master of the pages of a slide of the layout of
/// index `layout` in [`SlideSheet::layouts`] (`None` for the slides that
/// no layout gives areas), the slide being the first, third, fifth … of
/// the build when not `odd` and the second, fourth … otherwise. It is an
/// identifier, as `page(name)` takes, that starts with an underscore, as
/// the name of no master a project defines does.
pub fn master_name(layout: Option<usize>, odd: bool) -> EcoString {
    match layout {
        Some(layout) => eco_format!("_slide-{}-{layout}", u8::from(odd)),
        None => eco_format!("_slide-{}", u8::from(odd)),
    }
}

/// Splits the selected tree of a build into slides (SPEC §2.1, §11.3): the
/// styled tree with every block of each slide on the slide's page master
/// and speaker notes left out, and the slides; or `None` when nothing
/// starts a slide, so the build is a document of pages.
pub(crate) fn split(
    db: &dyn Db,
    build: Build<'_>,
    styled: &Styled,
    root: &Element,
) -> Option<(Styled, Slides)> {
    let selectors = break_selectors(db, styled)?;
    // A document that holds no element a selector names has no slides: the
    // initial `slide-break` names only `slide` (#967). Select keeps the
    // names of the elements it changes, and the only element it adds,
    // `script-number`, is inline, which starts no slide.
    let project = build.project(db);
    if let Some(uses) = crate::model::uses(
        db,
        project,
        build.variant(db).clone(),
        build.version(db).clone(),
    ) && selectors.iter().all(|s| {
        matches!(&s.subject().name, Some(NodeName::Element(name)) if !uses.names.contains(name))
    }) {
        return None;
    }
    let mut needs = Needs::default();
    for selector in &selectors {
        needs.add(selector);
    }
    let mut find = Find {
        db,
        project,
        selectors: &selectors,
        needs: &needs,
        starts: HashSet::new(),
        holds: HashSet::new(),
        whole: HashSet::new(),
        floats: HashSet::new(),
    };
    let siblings = [Child::Element(root)];
    find.visit(&siblings, 0, &mut Vec::new(), false);
    if find.starts.is_empty() {
        return None;
    }

    let sheet = &styled.slides;
    let mut plan = Plan {
        styled,
        starts: &find.starts,
        holds: &find.holds,
        whole: &find.whole,
        slides: Vec::new(),
        filled: false,
        pending: false,
        slide_of: HashMap::new(),
        shown: Vec::new(),
    };
    plan.visit(&styled.root);
    let mut numbering = Numbering {
        db,
        styled,
        slide_of: &plan.slide_of,
        elements: HashMap::new(),
        counters: plan.slides.iter().map(|_| Counter::new()).collect(),
        slides: &mut plan.slides,
    };
    collect_elements(root, &mut HashSet::new(), &mut numbering.elements);
    numbering.visit(&styled.root, None, 1, false);
    for (slide, counter) in numbering.slides.iter_mut().zip(&numbering.counters) {
        slide.steps = counter.highest;
    }
    let mut slides = plan.slides;
    let slide_of = plan.slide_of;
    let shown = plan.shown;

    // Each slide's master, by its layout (SPEC §11.3). The names alternate
    // between the slides that show something, so that one that shows
    // nothing does not join the slides around it on one page.
    let mut masters = Vec::with_capacity(slides.len());
    let mut odd = false;
    for (i, slide) in slides.iter_mut().enumerate() {
        let layout = match &slide.layout {
            Some(name) => {
                let found = sheet.layouts.iter().rposition(|l| l.name == *name);
                if found.is_none() {
                    diag::report(
                        db,
                        Diagnostic::warning(
                            slide.span,
                            eco_format!("no slide layout `{name}` is defined"),
                        )
                        .with_hint(
                            "a stylesheet defines a layout as `slide-layout \"Name\" { title: \
                             area(..); body: area(..); }`; the slide takes the first layout \
                             defined",
                        ),
                    );
                }
                found.or_else(|| (!sheet.layouts.is_empty()).then_some(0))
            }
            None => (!sheet.layouts.is_empty()).then_some(0),
        };
        masters.push(master_name(layout, odd));
        if shown[i] {
            odd = !odd;
        }
    }

    let mut restyler = Restyler::new(db, styled);
    let floats = find.floats;
    let root = rewrite(
        &styled.root,
        styled,
        &slide_of,
        &masters,
        &floats,
        &mut restyler,
    );
    restyler.finish();
    let made = slide_masters(db, build);
    let mut all = styled.masters.clone();
    all.extend(made.iter().cloned());
    // The page the paragraph builder breaks lines for first: that of the
    // first slide's master, which the slides of its layout share.
    let page = made
        .iter()
        .find(|m| m.name.as_ref() == Some(&masters[0]) && m.first && !m.left)
        .map_or_else(|| styled.page.clone(), |m| m.page.clone());
    let master = sheet.master();
    Some((
        Styled {
            root,
            page,
            masters: all,
            ..styled.clone()
        },
        Slides {
            master: master.map(|m| m.name.clone()),
            size: master.map_or(DEFAULT_SLIDE_SIZE, |m| m.size),
            slides: slides.into_iter().collect(),
        },
    ))
}

impl Slide {
    /// What step `step` of the slide leaves out, hides and emphasises
    /// (SPEC §10.1): each with all it holds.
    pub fn state(&self, step: u32) -> StepState {
        let mut state = StepState::default();
        for control in &self.controls {
            let on = control.steps.contains(step);
            match control.kind {
                ControlKind::Only if !on => state.absent.push(control.location),
                ControlKind::Paused
                | ControlKind::Uncover
                | ControlKind::Steps
                | ControlKind::Reveal
                    if !on =>
                {
                    state.hidden.push(control.location)
                }
                ControlKind::Alert if on => state.alerted.push(control.location),
                ControlKind::Pause if !on => state.pauses.push(control.location),
                _ => {}
            }
        }
        state
    }
}

impl Slides {
    /// Whether each slide shows once, at its last step, as a handout does
    /// (SPEC §10.4): where `animation` is `flatten` on the `doc` element of
    /// `styled`, the sequenced tree, or on the `#slide` element that is the
    /// slide.
    pub fn flattened(&self, styled: &Styled) -> Vec<bool> {
        let flatten = |node: &StyledNode| {
            matches!(
                styled.value(node, "animation"),
                Some(folio_component::Value::Keyword(k)) if k.as_str() == "flatten"
            )
        };
        let whole = flatten(&styled.root);
        let starts: HashMap<Location, &StyledNode> = styled
            .nodes()
            .into_iter()
            .filter(|node| matches!(node.name, NodeName::Element(_)))
            .map(|node| (node.location, node))
            .collect();
        self.slides
            .iter()
            .map(|slide| {
                whole
                    || (slide.element && starts.get(&slide.start).is_some_and(|node| flatten(node)))
            })
            .collect()
    }
}

/// What a step of a slide leaves out, hides and emphasises (SPEC §10.1).
#[derive(Debug, Clone, Default, Eq, PartialEq, Hash)]
pub struct StepState {
    /// The elements present on other steps only, taking no space on this
    /// one (`#only`).
    pub absent: Vec<Location>,
    /// The elements whose space this step keeps, but which it does not
    /// show (`#uncover`, after a `#pause`, `steps:`, `reveal`).
    pub hidden: Vec<Location>,
    /// The elements this step emphasises (`#alert`).
    pub alerted: Vec<Location>,
    /// The pauses this step has not reached: the text after each in its
    /// paragraph is hidden, its space kept, as the elements after it are
    /// ([`Self::hidden`]).
    pub pauses: Vec<Location>,
}

/// Every element of a document tree, by location.
fn collect_elements<'a>(
    element: &'a Element,
    seen: &mut HashSet<(usize, usize)>,
    out: &mut HashMap<Location, &'a Element>,
) {
    out.insert(element.location, element);
    for (_, value) in element.fields.iter() {
        collect_value(value, seen, out);
    }
}

/// The elements a field's value holds: content, or content in arrays and
/// dictionaries. A value shares its parts, and `a = (a, a)` forty times is
/// a list of 2^40 items (#491), so each list and dictionary is looked at
/// once, by its storage, in `seen`: the elements it holds are the same
/// wherever it is (#928).
fn collect_value<'a>(
    value: &'a crate::eval::Value,
    seen: &mut HashSet<(usize, usize)>,
    out: &mut HashMap<Location, &'a Element>,
) {
    match value {
        crate::eval::Value::Content(content) => {
            for child in crate::style::content_elements(content) {
                collect_elements(child, seen, out);
            }
        }
        crate::eval::Value::Array(items) | crate::eval::Value::Call(_, items)
            if seen.insert((items.storage(), items.len())) =>
        {
            for item in items.iter() {
                collect_value(item, seen, out);
            }
        }
        crate::eval::Value::Dict(dict) if seen.insert((dict.storage(), dict.len())) => {
            for (_, item) in dict.iter() {
                collect_value(item, seen, out);
            }
        }
        _ => {}
    }
}

/// Numbers the steps of a build's slides (SPEC §10.1): walks each slide in
/// document order with its pause counter, recording its controls.
struct Numbering<'a> {
    db: &'a dyn Db,
    styled: &'a Styled,
    slide_of: &'a HashMap<Key, usize>,
    elements: HashMap<Location, &'a Element>,
    counters: Vec<Counter>,
    slides: &'a mut Vec<Slide>,
}

impl Numbering<'_> {
    /// Visits a node on slide `slide` (`None` off slides), whose parent on
    /// the same slide is visible from step `from`; `revealed` where its
    /// parent is a list whose items are revealed.
    fn visit(&mut self, node: &StyledNode, slide: Option<usize>, from: u32, revealed: bool) {
        let key = (node.location, node.name.clone());
        let own = self.slide_of.get(&key).copied();
        let (slide, mut from) = match (own, slide) {
            (Some(own), Some(parent)) if own == parent => (Some(own), from),
            (Some(own), _) => (Some(own), 1),
            (None, parent) => (parent, from),
        };
        let Some(s) = slide else {
            for child in &node.children {
                self.visit(child, None, 1, false);
            }
            return;
        };
        if node.location == self.slides[s].start && self.slides[s].transition.is_none() {
            // A transition without a duration of its own takes the
            // block's `duration` (SPEC §10.2).
            self.slides[s].transition = self
                .styled
                .value(node, "transition")
                .and_then(Effect::of)
                .map(|mut effect| {
                    if effect.duration.is_none()
                        && let Some(folio_component::Value::Duration(d)) =
                            self.styled.value(node, "duration")
                    {
                        effect.duration = Some(*d);
                    }
                    effect
                });
        }
        // A node that is not an element, such as a part, passes on whether
        // its parent's items are revealed (#920).
        let NodeName::Element(name) = &node.name else {
            for child in &node.children {
                self.visit(child, slide, from, revealed);
            }
            return;
        };
        // Speaker notes are not on the slide's pages.
        if role(self.styled, node) == Some(SlideRole::Notes) {
            return;
        }
        let builtin = name.namespace.is_none();
        let element = self.elements.get(&node.location).copied();
        if builtin && name.name.as_str() == "pause" {
            let step = self.counters[s].pause();
            self.record(s, node, ControlKind::Pause, steps_from(step));
            return;
        }
        // What follows a pause on its slide, outermost first.
        let paused = self.counters[s].paused;
        if paused > from {
            from = paused;
            self.record(s, node, ControlKind::Paused, steps_from(paused));
        }
        let control = |kind| (kind, "on");
        let own_control = match (builtin, name.name.as_str()) {
            (true, "only") => Some(control(ControlKind::Only)),
            (true, "uncover") => Some(control(ControlKind::Uncover)),
            (true, "alert") => Some(control(ControlKind::Alert)),
            _ => None,
        };
        let spec = |kind: ControlKind, field: &str, this: &mut Self| {
            let text = match element.and_then(|e| e.field(field)) {
                Some(crate::eval::Value::Str(text)) => text.clone(),
                Some(crate::eval::Value::Int(n)) => eco_format!("{n}"),
                _ => return,
            };
            match this.counters[s].resolve(&text) {
                Ok(steps) => this.record(s, node, kind, steps),
                Err(message) => diag::report(this.db, Diagnostic::error(node.span, message)),
            }
        };
        if let Some((kind, field)) = own_control {
            spec(kind, field, self);
        }
        spec(ControlKind::Steps, "steps", self);
        // `step: next` from a stylesheet: the element appears from the
        // step after the highest its slide has named so far, its space
        // kept, and holds nothing after it back (SPEC §10.1, D-103-4): on
        // a slide of questions, the first answer on step 2, the next on
        // step 3.
        // An element's own `steps:` field wins, and a step control's own
        // steps.
        let own_steps =
            own_control.is_some() || element.is_some_and(|e| e.field("steps").is_some());
        if !own_steps
            && matches!(
                self.styled.value(node, "step"),
                Some(folio_component::Value::Keyword(k)) if k.as_str() == "next"
            )
        {
            let next = self.counters[s].highest + 1;
            match self.counters[s].resolve(&eco_format!("{next}-")) {
                Ok(steps) => self.record(s, node, ControlKind::Steps, steps),
                Err(message) => diag::report(self.db, Diagnostic::error(node.span, message)),
            }
        }
        // Only the built-in items of a revealed list are steps (SPEC §10.1).
        if revealed
            && builtin
            && matches!(name.name.as_str(), "list-item" | "enum-item" | "terms-item")
        {
            match self.counters[s].resolve("+-") {
                Ok(steps) => self.record(s, node, ControlKind::Reveal, steps),
                Err(message) => diag::report(self.db, Diagnostic::error(node.span, message)),
            }
        }
        let reveals = builtin
            && matches!(name.name.as_str(), "list" | "enum" | "terms")
            && matches!(
                self.styled.value(node, "reveal"),
                Some(folio_component::Value::Bool(true))
            );
        for child in &node.children {
            self.visit(child, slide, from, reveals);
        }
    }

    /// Records a control on slide `slide`.
    fn record(
        &mut self,
        slide: usize,
        node: &StyledNode,
        kind: ControlKind,
        steps: super::steps::StepSet,
    ) {
        let effect = |name: &str| self.styled.value(node, name).and_then(Effect::of);
        let effects = Effects {
            entrance: effect("entrance"),
            exit: effect("exit"),
            emphasis: effect("emphasis-effect"),
            state: effect("state-effect"),
            duration: match self.styled.value(node, "duration") {
                Some(folio_component::Value::Duration(d)) => Some(*d),
                _ => None,
            },
        };
        self.slides[slide].controls.push(StepControl {
            kind,
            location: node.location,
            span: node.span,
            steps,
            effects,
        });
    }
}

/// The steps from `step` on.
fn steps_from(step: u32) -> super::steps::StepSet {
    super::steps::StepSet {
        ranges: EcoVec::from([(step, None)]),
    }
}

/// The selectors that the `doc` element's computed `slide-break` names,
/// or `None` for `none`.
fn break_selectors(db: &dyn Db, styled: &Styled) -> Option<Vec<Selector>> {
    let Some(folio_component::Value::Array(items)) = styled.value(&styled.root, "slide-break")
    else {
        return None;
    };
    let selectors: Vec<Selector> = items
        .iter()
        .filter_map(|item| match item {
            folio_component::Value::Str(text) => match styled.slides.breaks.get(text) {
                Some(selector) => Some(selector.clone()),
                // The initial value, which no stylesheet compiled.
                None if text.as_str() == "slide" => Some(Selector {
                    steps: EcoVec::from([(
                        None,
                        Compound {
                            name: Some(NodeName::Element(QualifiedName::unqualified(
                                Name::new("slide").expect("an identifier"),
                            ))),
                            ..Compound::default()
                        },
                    )]),
                }),
                // A selector compiled where the build does not keep it, as
                // in a component's default stylesheet.
                None => {
                    diag::report(
                        db,
                        Diagnostic::warning(
                            styled.root.span,
                            eco_format!(
                                "`slide-break` names `{text}`, which this build cannot read, \
                                 so it starts no slide"
                            ),
                        )
                        .with_hint("set `slide-break` in a stylesheet of the project"),
                    );
                    None
                }
            },
            _ => None,
        })
        .collect();
    (!selectors.is_empty()).then_some(selectors)
}

/// A node of the styled tree by what pairs it with the document tree: its
/// location and its name, which tells an element from its parts.
type Key = (Location, NodeName);

/// Finds the blocks of the document tree that start slides.
struct Find<'a> {
    db: &'a dyn Db,
    project: Project,
    selectors: &'a [Selector],
    needs: &'a Needs,
    /// The blocks that `slide-break` matches.
    starts: HashSet<Key>,
    /// The nodes that hold such a block, below themselves.
    holds: HashSet<Key>,
    /// The `#slide` elements among the starts: each is one slide, whatever
    /// it holds.
    whole: HashSet<Key>,
    /// The floats, which slides set where they are written.
    floats: HashSet<Location>,
}

impl Find<'_> {
    /// Visits child `i` of `siblings`, below the nodes `above`, inside a
    /// `#slide` that starts a slide when `inside`: nothing there starts
    /// another, but its floats are found. The selectors of `slide-break`
    /// are single compounds, so a node is matched by its own view, made
    /// only for a node whose name one of them may match.
    fn visit(&mut self, siblings: &[Child<'_>], i: usize, above: &mut Vec<Key>, inside: bool) {
        let child = siblings[i];
        let mut inside = inside;
        let key = match child {
            Child::Element(element) => {
                let name = NodeName::Element(element.name.clone());
                let kind = crate::model::schema(self.db, self.project, &element.name)
                    .map(|schema| schema.kind);
                if kind == Some(ElementKind::Float) {
                    self.floats.insert(element.location);
                }
                let named = self
                    .selectors
                    .iter()
                    .any(|s| s.subject().name.as_ref().is_none_or(|n| *n == name));
                let key = (element.location, name);
                let block = matches!(kind, Some(ElementKind::Block | ElementKind::Slide));
                if named && !inside && !above.is_empty() && block {
                    let view = plain_view(siblings, i, Role::Subject, self.needs);
                    if self.selectors.iter().any(|s| s.matches(&[&view])) {
                        self.holds.extend(above.iter().cloned());
                        self.starts.insert(key.clone());
                        // A `#slide` is one slide, whatever its blocks are.
                        if kind == Some(ElementKind::Slide) {
                            self.whole.insert(key.clone());
                            inside = true;
                        }
                    }
                }
                // Inline content, floats and notes hold no block that
                // starts a slide, nor a float.
                if !above.is_empty() && !block {
                    return;
                }
                key
            }
            Child::Part(name, _) => match (above.last(), Name::new(name)) {
                (Some((location, _)), Some(name)) => (*location, NodeName::Part(name)),
                _ => return,
            },
        };
        let children = child.nodes();
        if children.is_empty() {
            return;
        }
        above.push(key);
        for j in 0..children.len() {
            self.visit(&children, j, above, inside);
        }
        above.pop();
    }
}

/// Plans the slides of a styled tree in document order: which slide each
/// node is on.
struct Plan<'a> {
    styled: &'a Styled,
    starts: &'a HashSet<Key>,
    holds: &'a HashSet<Key>,
    whole: &'a HashSet<Key>,
    slides: Vec<Slide>,
    /// Whether the last slide has a block.
    filled: bool,
    /// Whether the next block starts a slide: it follows a `#slide`.
    pending: bool,
    /// The slide of each node whose blocks are on one slide, and of each
    /// node that holds a block that starts one, the slide of its first
    /// block.
    slide_of: HashMap<Key, usize>,
    /// Whether each slide shows anything on its pages.
    shown: Vec<bool>,
}

impl Plan<'_> {
    /// Plans a node and what it holds; gives the slide it starts on.
    fn visit(&mut self, node: &StyledNode) -> usize {
        let key = (node.location, node.name.clone());
        let element = matches!(node.name, NodeName::Element(_));
        let before = self.slides.len();
        if self.starts.contains(&key) && (self.slides.is_empty() || self.filled || self.pending) {
            self.open(node);
        }
        if self.holds.contains(&key) && !self.whole.contains(&key) {
            let mut first = None;
            for child in &node.children {
                let slide = self.visit(child);
                first.get_or_insert(slide);
            }
            let slide = match first {
                Some(slide) => slide,
                None => self.current(node),
            };
            // The node comes before its blocks in document order: where its
            // first slide starts at it or inside it, its layout and role
            // are that slide's, before theirs; otherwise they come after
            // those of the slide's earlier blocks.
            if slide >= before {
                self.own_roles(node, slide);
            } else {
                self.roles(node, slide, false);
            }
            self.slide_of.insert(key, slide);
            return slide;
        }
        let slide = self.current(node);
        self.roles(node, slide, true);
        if element {
            self.slides[slide].blocks.push(node.location);
        }
        // What a slide's pages show: a block that is no speaker note, and no
        // empty `#slide`.
        let empty = self.whole.contains(&key) && node.children.is_empty();
        if !empty && role(self.styled, node) != Some(SlideRole::Notes) {
            self.shown[slide] = true;
        }
        self.slide_of.insert(key.clone(), slide);
        self.filled = true;
        if self.whole.contains(&key) {
            self.pending = true;
        }
        slide
    }

    /// Opens a slide at `node`.
    fn open(&mut self, node: &StyledNode) {
        self.slides.push(Slide {
            start: node.location,
            span: node.span,
            element: self.whole.contains(&(node.location, node.name.clone())),
            blocks: EcoVec::new(),
            layout: None,
            title: None,
            pictures: EcoVec::new(),
            notes: EcoVec::new(),
            steps: 1,
            controls: EcoVec::new(),
            transition: None,
        });
        self.shown.push(false);
        self.filled = false;
        self.pending = false;
    }

    /// The slide a block at `node` is on: the last one, or a new one where
    /// there is none or a `#slide` came before.
    fn current(&mut self, node: &StyledNode) -> usize {
        if self.slides.is_empty() || self.pending {
            self.open(node);
        }
        self.slides.len() - 1
    }

    /// Records the slide role and layout of `node`, which holds blocks that
    /// start slides, on `slide`, the slide of its first block: they come
    /// before those of its blocks.
    fn own_roles(&mut self, node: &StyledNode, slide: usize) {
        if !matches!(node.name, NodeName::Element(_)) {
            return;
        }
        let styled = self.styled;
        let slide = &mut self.slides[slide];
        if let Some(folio_component::Value::Str(name)) = styled.value(node, "slide-layout") {
            slide.layout = Some(name.clone());
        }
        match role(styled, node) {
            Some(SlideRole::Title) => slide.title = Some(node.location),
            Some(SlideRole::Picture) => slide.pictures.insert(0, node.location),
            Some(SlideRole::Notes) => slide.notes.insert(0, node.location),
            None => {}
        }
    }

    /// Records the slide roles and layouts of `node`, and with `deep` of
    /// what it holds, on slide `slide`.
    fn roles(&mut self, node: &StyledNode, index: usize, deep: bool) {
        let NodeName::Element(_) = node.name else {
            if deep {
                for child in &node.children {
                    self.roles(child, index, deep);
                }
            }
            return;
        };
        let styled = self.styled;
        let slide = &mut self.slides[index];
        if slide.layout.is_none()
            && let Some(folio_component::Value::Str(name)) = styled.value(node, "slide-layout")
        {
            slide.layout = Some(name.clone());
        }
        match role(styled, node) {
            Some(SlideRole::Title) => {
                slide.title.get_or_insert(node.location);
            }
            Some(SlideRole::Picture) => slide.pictures.push(node.location),
            Some(SlideRole::Notes) => {
                slide.notes.push(node.location);
                return;
            }
            None => {}
        }
        if deep {
            for child in &node.children {
                self.roles(child, index, deep);
            }
        }
    }
}

/// What a node is on its slide: its computed `slide-role` (SPEC §11.3).
#[derive(Debug, Copy, Clone, Eq, PartialEq)]
enum SlideRole {
    /// The slide's title.
    Title,
    /// A picture.
    Picture,
    /// Speaker notes.
    Notes,
}

/// The slide role of a node, if it has one.
fn role(styled: &Styled, node: &StyledNode) -> Option<SlideRole> {
    match styled.value(node, "slide-role")? {
        folio_component::Value::Keyword(k) => match k.as_str() {
            "title" => Some(SlideRole::Title),
            "picture" => Some(SlideRole::Picture),
            "notes" => Some(SlideRole::Notes),
            _ => None,
        },
        _ => None,
    }
}

/// `node` with each node that [`Plan`] put on one slide, and each that
/// holds a block starting one, on the master of its slide, and without the
/// speaker notes, which the pages of slides leave out.
fn rewrite(
    node: &StyledNode,
    styled: &Styled,
    slide_of: &HashMap<Key, usize>,
    masters: &[EcoString],
    floats: &HashSet<Location>,
    restyler: &mut Restyler<'_>,
) -> StyledNode {
    let key = (node.location, node.name.clone());
    let mut style = match slide_of.get(&key) {
        Some(&slide) => restyler.on_master(&node.style, &masters[slide]),
        None => node.style.clone(),
    };
    // A float stays on its slide: it is set where it is written.
    if matches!(node.name, NodeName::Element(_)) && floats.contains(&node.location) {
        style = restyler.here(&style);
    }
    let children = node
        .children
        .iter()
        .filter(|child| {
            !(matches!(child.name, NodeName::Element(_))
                && role(styled, child) == Some(SlideRole::Notes))
        })
        .map(|child| rewrite(child, styled, slide_of, masters, floats, restyler))
        .collect();
    StyledNode {
        style,
        children,
        ..node.clone()
    }
}
