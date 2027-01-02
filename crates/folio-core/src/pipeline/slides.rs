//! Slides (SPEC §10.1, §11.3): what the stylesheets say of slides, which
//! the style stage compiles ([`SlideSheet`]), and the slides the Sequence
//! stage splits a build's selected tree into ([`Slides`]).
//!
//! Slides are explicit (D-1014-1): each `#slide[..]` element of the
//! selected tree, an element of the kind `slide`, is a slide, whatever it
//! holds. The one exception (D-1314-1): in a build that makes a deck, each
//! instance of an element that a component declares a slide
//! ([`folio_component::SlideDecl`]), such as the exam's `question`, is a
//! slide too, with what it holds. Which builds those are the `doc`
//! element's `presentation` says (`Presentation`): `deck` every
//! build, and `auto`, its initial value, a build of a document with a
//! `#slide` and a PowerPoint or live build, so that a paper's PDF is the
//! paper and its PowerPoint file a deck of its questions. A slide inside
//! another, of either kind, is part of it. A build in which no slide
//! stands, or whose `presentation` is `handout` (D-1014-6), is not
//! sequenced: its tree passes on unchanged, as a document of pages.
//!
//! What stands outside the slides is on no slide (D-1014-3, D-1014-5): a
//! heading starts a deck section ([`DeckSection`]), and every other block
//! is a handout note of the slide before it, or of its section or the
//! deck where no slide of theirs precedes it. The slides record both for
//! the targets that read them (PowerPoint sections, PDF bookmarks and
//! handouts), and their pages leave them out.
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

use std::collections::{HashMap, HashSet};
use std::sync::Arc;

use ecow::{EcoString, EcoVec, eco_format};
use folio_component::{Abs, ElementKind, Location, Name, Point, Rect, Scalar, Size};
use folio_syntax::{Span, SyntaxNode};

use super::steps::{ControlKind, Counter, Effect, Effects, StepControl};
use crate::db::{Build, Db, Project, component_host};
use crate::diag::{self, Diagnostic};
use crate::eval::Element;
use crate::layout::{AlignContent, Containers};
use crate::project::ProjectPath;
use crate::style::{
    Child, Decl, MasterStyle, NodeName, Restyler, Styled, StyledNode, slide_masters,
};

/// What a build's stylesheets say of slides (SPEC §11.3): the slide
/// masters and layouts.
#[derive(Debug, Clone, Default, Eq, PartialEq, Hash)]
pub struct SlideSheet {
    /// The slide masters, in cascade order.
    pub masters: EcoVec<SlideMaster>,
    /// The slide layouts, in cascade order.
    pub layouts: EcoVec<SlideLayout>,
}

impl SlideSheet {
    /// The layout of a name: the last one the stylesheets define of that
    /// name.
    pub fn layout(&self, name: &str) -> Option<&SlideLayout> {
        self.layouts.iter().rev().find(|l| l.name == name)
    }

    /// The index in [`Self::masters`] of the master of a name: the last
    /// one the stylesheets define of that name.
    pub fn named(&self, name: &str) -> Option<usize> {
        self.masters.iter().rposition(|m| m.name == name)
    }

    /// The index in [`Self::masters`] of the deck's slide master (SPEC
    /// §11.3, D-1014-2): the one the `doc` element's `slide-master`
    /// names, `chosen`, or else the last one the stylesheets define, as a
    /// later rule wins over an earlier one. `None` where they define none.
    pub fn deck_master(&self, chosen: Option<&folio_component::Value>) -> Option<usize> {
        match chosen {
            Some(folio_component::Value::Str(name)) => self.named(name),
            _ => None,
        }
        .or_else(|| self.masters.len().checked_sub(1))
    }
}

/// A slide master (SPEC §11.3): `slide-master "School" { .. }`.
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
    /// Its `footer` as its slides' pages print it (D-2227-2), in PDF and
    /// live builds; the PowerPoint writer reads the placeholder's rule.
    pub(crate) footer: Option<crate::style::SlideFooter>,
}

impl SlideMaster {
    /// The colour its `background` declaration fills its slides with, if
    /// it has one (SPEC §11.3): the last one, where it is a colour.
    pub fn background(&self) -> Option<folio_component::Color> {
        let id = crate::style::builtin_id_of("background");
        let decl = self.declarations.iter().rfind(|decl| decl.prop == id)?;
        match &decl.value {
            crate::style::DeclValue::Value(declared) => {
                match crate::style::compute(declared, Abs::pt(12.0)).ok()? {
                    folio_component::Value::Color(color) => Some(color),
                    _ => None,
                }
            }
            crate::style::DeclValue::Template(_) | crate::style::DeclValue::Drawn(..) => None,
        }
    }

    /// Whether its `footer` prints something, which `content: none` does
    /// not: `None` where it has no footer.
    pub(crate) fn prints_footer(&self) -> Option<bool> {
        use folio_syntax::ast::{Expr, PlaceholderRule};
        let footer = self.placeholder("footer")?;
        let rule = footer.rule.cast::<PlaceholderRule<'_>>()?;
        let content = (rule.declarations())
            .rfind(|d| d.namespace().is_none() && d.property().get() == "content");
        let first = content.and_then(|content| content.groups().into_iter().next());
        Some(first.is_some_and(|first| !matches!(first.as_slice(), [Expr::None(_)])))
    }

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

/// The declaration of a slide layout that is no area: where the areas that
/// share a top stand as one row (SPEC §11.3, D-2059-1).
pub const ALIGN_AREAS: &str = "align-areas";

/// The keywords [`ALIGN_AREAS`] takes, the initial one first.
pub const ALIGN_AREAS_VALUES: [&str; 4] = ["auto", "start", "center", "end"];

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
    /// Where the areas that share a top stand as one row (`align-areas`,
    /// D-2059-1); `None` where each stands by itself.
    pub align_areas: Option<AlignContent>,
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

    /// Where the row an area is in starts (`align-areas`, SPEC §11.3,
    /// D-2059-1): the place in [`Self::areas`] of the first area as high as
    /// it on the slide. `None` for one that stands by itself: `title`, one
    /// with a rule of its own, one no other shares its top with, and any on
    /// a layout without `align-areas`. An area with a rule of its own still
    /// makes a row of those beside it.
    fn row(&self, area: &Area) -> Option<usize> {
        const SLACK: f64 = 1e-9;
        self.align_areas?;
        if area.name.as_str() == "title" || area.align.is_some() {
            return None;
        }
        let mut beside = self.areas.iter().enumerate().filter(|(_, other)| {
            other.name.as_str() != "title"
                && (other.y.get() - area.y.get()).abs() <= SLACK
                // The last of its name is the area.
                && self
                    .area(other.name.as_str())
                    .is_some_and(|last| std::ptr::eq(last, *other))
        });
        let (first, _) = beside.next()?;
        beside.next().map(|_| first)
    }

    /// Whether `align-areas` places any of its areas as a row.
    pub(crate) fn has_rows(&self) -> bool {
        self.areas.iter().any(|area| self.row(area).is_some())
    }

    /// Its area of a name: the last one it declares.
    pub fn area(&self, name: &str) -> Option<&Area> {
        self.areas.iter().rev().find(|a| a.name.as_str() == name)
    }

    /// The top and the foot of its `body` area, from the top of
    /// [`Self::content`]: where `align-content` places a slide's content
    /// (D-1634-1). `None` for a layout without one.
    pub fn body_area(&self, size: Size) -> Option<(Abs, Abs)> {
        let area = self.area("body")?;
        let top = size.height * area.y.get() - self.content(size)?.origin.y;
        Some((top, top + size.height * area.height.get()))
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
    /// Where its content stands in it, by its rule in the layout, `timer {
    /// align-content: center; }` (D-1640-1); `None` where the slide's
    /// `align-content` says.
    pub align: Option<AlignContent>,
}

impl Area {
    /// Whether it is one of the two areas whose content flows in the box
    /// around them where the layout has no other and no block asks for one
    /// (D-1640-2).
    fn flows(&self) -> bool {
        matches!(self.name.as_str(), "title" | "body")
    }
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

/// The slides of a build (SPEC §10.1, §11.3), in document order, with the
/// deck sections and handout notes between them.
#[derive(Debug, Clone, Eq, PartialEq, Hash)]
pub struct Slides {
    /// The slide master the slides are pages of: its name, or `None` for
    /// the default slide master of a build whose stylesheets define none.
    pub master: Option<EcoString>,
    /// The size of every slide.
    pub size: Size,
    /// The slides.
    pub slides: EcoVec<Slide>,
    /// The deck sections (D-1014-3): one for each heading outside the
    /// slides, in document order, whatever its level.
    pub sections: EcoVec<DeckSection>,
    /// The deck's own handout notes (D-1014-5): the blocks outside the
    /// slides before the first slide and the first deck section, such as
    /// an introduction.
    pub handout_notes: EcoVec<Location>,
}

/// A slide: a `#slide` element and what it holds, or an element a
/// component declares a slide (D-1314-1), such as an exam's question.
#[derive(Debug, Clone, Eq, PartialEq, Hash)]
pub struct Slide {
    /// The `#slide` element, or the element a component declares a slide.
    pub start: Location,
    /// That element in its source.
    pub span: Span,
    /// The blocks the slide holds at the top: the elements the `#slide`
    /// holds, in document order, with a section's blocks in its place; or
    /// the element a component declares a slide, alone.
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
    /// The steps of those of its [`Self::notes`] that hold on some steps
    /// only (`#speaker("3")[..]`, SPEC §10.1), in document order.
    pub note_steps: EcoVec<(Location, super::steps::StepSet)>,
    /// Its black steps (`#blackout`, SPEC §10.1): each is an empty black
    /// page, whatever the slide holds.
    pub black: super::steps::StepSet,
    /// Its handout notes (D-1014-5): the blocks outside the slides after
    /// it, up to the next slide or deck section, in document order. They
    /// are on no slide.
    pub handout_notes: EcoVec<Location>,
    /// The deck section it is in: an index in [`Slides::sections`], or
    /// `None` for a slide before the first deck section.
    pub section: Option<usize>,
    /// How many steps it has (§10.1): the highest step its controls and its
    /// speaker notes name, and at least 1, and in a deck one more for each of its
    /// [`Self::moments`].
    pub steps: u32,
    /// The moments after its last step at which the dynamic elements that
    /// PowerPoint plays restyle others (SPEC §10.5, D-1712-2), each a step
    /// after it: those of a clock in the order of their times, then those of
    /// each element that clicks change, one element after another. Empty in every other build.
    pub moments: EcoVec<Moment>,
    /// What the dynamic elements of a slide with [`Self::moments`] hide
    /// before the first of them, its space kept.
    pub start_hidden: EcoVec<Location>,
    /// Its step controls, in document order ([`super::steps`]).
    pub controls: EcoVec<StepControl>,
    /// How it is entered (SPEC §10.2): the computed `transition` of the
    /// `#slide` element.
    pub transition: Option<Effect>,
    /// Its slide master (SPEC §11.3, D-1014-2): the name of the master its
    /// computed `slide-master` names, or of the deck's where it names none
    /// or one no stylesheet defines; `None` where the stylesheets define
    /// no master.
    pub master: Option<EcoString>,
    /// Its own background (SPEC §11.3): the computed `slide-background` of
    /// the `#slide` element, over its master's `background`.
    pub background: Option<folio_component::Color>,
    /// The tokens the `#slide` element sets for its subtree (SPEC §5.1),
    /// which its furniture is styled in (D-1638-1); `None` where they are
    /// the document's.
    pub scope: Option<Arc<crate::style::TokenScope>>,
    /// Where its content stands in its layout's `body` area (SPEC §11.3,
    /// D-1634-1): the computed `align-content` of the `#slide` element, or
    /// that of `doc` where it is `auto`. A section-header slide holds a
    /// title alone, which stays at its place. The rule of the layout's
    /// `body` area sets it over both (D-1640-1).
    pub align_content: AlignContent,
    /// Where its blocks stand, on a slide whose layout's areas each hold
    /// blocks of their own (D-1640-1, D-1640-2); `None` for one that sets
    /// its content in the box around them.
    pub areas: Option<Arc<SlideAreas>>,
}

/// A moment of a slide's dynamic elements that PowerPoint plays
/// ([`Slide::moments`]).
#[derive(Debug, Clone, Eq, PartialEq, Hash)]
pub struct Moment {
    /// What brings it.
    pub cause: Cause,
    /// What their states hide at it, its space kept.
    pub hidden: EcoVec<Location>,
}

/// What brings a [`Moment`].
#[derive(Debug, Clone, Copy, Eq, PartialEq, Hash)]
pub enum Cause {
    /// The clock, this long after the elements start.
    Time(std::time::Duration),
    /// A click on the dynamic element at a location, by its number from 1.
    Click(Location, u32),
}

impl Slide {
    /// The last step its controls name: those after it are its
    /// [`Self::moments`].
    pub fn last_step(&self) -> u32 {
        let moments = u32::try_from(self.moments.len()).unwrap_or(u32::MAX);
        self.steps.saturating_sub(moments).max(1)
    }

    /// Whether layout aligns any of its content (`align-content`), or
    /// starts areas at one height (`align-areas`).
    pub fn aligns(&self) -> bool {
        self.align_content != AlignContent::Start
            || self
                .areas
                .iter()
                .flat_map(|areas| &areas.areas)
                .any(|area| area.align != AlignContent::Start || area.row.is_some())
    }
}

/// The areas of a slide and the blocks that stand in them (`slide-area`,
/// SPEC §11.3, D-1640-1).
#[derive(Debug, Clone, Eq, PartialEq, Hash)]
pub struct SlideAreas {
    /// The areas of its layout that hold blocks, in the layout's order.
    pub areas: EcoVec<PlacedArea>,
    /// The area of each block that stands in one, as an index in
    /// [`Self::areas`], in document order. A block inside another of them,
    /// such as one in a step control, leaves it for its own area.
    pub blocks: EcoVec<(Location, usize)>,
}

impl SlideAreas {
    /// The area a block stands in, if it stands in one of its own.
    pub fn of(&self, block: Location) -> Option<usize> {
        self.blocks
            .iter()
            .find(|(location, _)| *location == block)
            .map(|&(_, area)| area)
    }

    /// Whether an area shares its row with another that holds something, so
    /// that its content stands where the row's does.
    pub fn in_row(&self, area: usize) -> bool {
        let row = self.areas.get(area).and_then(|a| a.row);
        row.is_some() && self.areas.iter().filter(|a| a.row == row).count() > 1
    }

    /// The area `body`, which holds what no other does, if it holds
    /// anything.
    pub fn body(&self) -> Option<usize> {
        self.areas.iter().position(|a| a.name.as_str() == "body")
    }
}

/// An area of a layout on a slide, with where it lies.
#[derive(Debug, Clone, Eq, PartialEq, Hash)]
pub struct PlacedArea {
    /// Its name.
    pub name: Name,
    /// Its box, from the top left of [`SlideLayout::content`].
    pub rect: Rect,
    /// Where its content stands in it; for an area in a row, where the
    /// tallest content of the row does.
    pub align: AlignContent,
    /// The row it is in, by a number the areas of a row share
    /// (`align-areas`, D-2059-1): their contents start at one height.
    pub row: Option<usize>,
}

/// A deck section (SPEC §11.3, D-1014-3): a heading outside the slides and
/// the slides after it, up to the next heading outside them. It is on no
/// slide.
#[derive(Debug, Clone, Eq, PartialEq, Hash)]
pub struct DeckSection {
    /// The heading.
    pub heading: Location,
    /// That heading in its source.
    pub span: Span,
    /// Its level.
    pub level: i64,
    /// The index in [`Slides::slides`] of the first slide after it: the
    /// section holds the slides from there up to the first of the next
    /// section of its level or a higher one.
    pub first: usize,
    /// Its section-header slide (SPEC §11.3): where the heading's computed
    /// `slide-layout` is set, the heading is a slide of its own, on that
    /// layout and titled by it, the section's first, at this index in
    /// [`Slides::slides`]. `None` where the heading is on no slide.
    pub slide: Option<usize>,
    /// The `section` element the model made of the heading, which holds
    /// the section's slides in the sequenced tree; `None` where the
    /// heading has none. Where the heading is on no slide, the section
    /// shows no heading, and the PDF writer tags it as a group, not a
    /// section, so that the headings of its slides are not a level below
    /// one that is not there (SPEC §11.1).
    pub holder: Option<Location>,
    /// Its handout notes (D-1014-5): the blocks outside the slides after
    /// its heading and before its first slide, such as its opening text.
    pub handout_notes: EcoVec<Location>,
}

/// The name of the page master of the pages of a slide on the slide
/// master of index `master` in [`SlideSheet::masters`] (`None` where the
/// stylesheets define none) and of the layout of index `layout` in
/// [`SlideSheet::layouts`] (`None` for the slides that no layout gives
/// areas), the slide being the first, third, fifth … of the build when
/// not `odd` and the second, fourth … otherwise. It is an identifier, as
/// `page(name)` takes, that starts with an underscore, as the name of no
/// master a project defines does.
pub fn master_name(master: Option<usize>, layout: Option<usize>, odd: bool) -> EcoString {
    let mut name = EcoString::from("_slide");
    if let Some(master) = master {
        name.push_str(&eco_format!("-m{master}"));
    }
    name.push_str(&eco_format!("-{}", u8::from(odd)));
    if let Some(layout) = layout {
        name.push_str(&eco_format!("-{layout}"));
    }
    name
}

/// Whether `name` is one of the named fields a `#slide` says of itself
/// (D-1638-1): not its body, a field every element has or a target's
/// copy of one (`override@pptx`), nor one of its schema's.
pub(crate) fn is_own_field(schema: Option<&folio_component::ElementSchema>, name: &str) -> bool {
    name != folio_component::BODY
        && !name.contains('@')
        && !folio_component::UNIVERSAL_FIELDS.contains(&name)
        && !schema.is_some_and(|s| s.field(name).is_some())
}

/// A node and everything inside it, in order.
fn descendants(node: &SyntaxNode) -> Vec<&SyntaxNode> {
    let mut out = vec![node];
    for child in node.children() {
        out.extend(descendants(child));
    }
    out
}

/// Warns of each named field of a `#slide` that no header or footer
/// prints (D-1638-1), a master's PowerPoint footer included, unless one
/// calls a component's furniture function, which may read any.
fn unread_fields(
    db: &dyn Db,
    build: Build<'_>,
    slides: &[Slide],
    elements: &HashMap<Location, &Element>,
    sheet: &SlideSheet,
) {
    let cascade = crate::style::cascade(db, build);
    let Some(mut read) = crate::style::slide_fields_read(cascade) else {
        return;
    };
    // And what the masters' footers print in PowerPoint (`field(slide.x)`).
    for master in &sheet.masters {
        if let Some(footer) = master.placeholder("footer") {
            for node in descendants(&footer.rule) {
                if let Some(access) = node.cast::<folio_syntax::ast::FieldAccess<'_>>()
                    && let folio_syntax::ast::Expr::Ident(of) = access.target()
                    && of.get() == "slide"
                {
                    read.insert(access.field().get().clone());
                }
            }
        }
    }
    let project = build.project(db);
    for slide in slides {
        let Some(element) = elements.get(&slide.start) else {
            continue;
        };
        if element.name.namespace.is_some() || element.name.name.as_str() != "slide" {
            continue;
        }
        let schema = crate::model::schema(db, project, &element.name);
        for (name, _) in element.fields.iter() {
            if !is_own_field(schema, name) || read.contains(name.as_str()) {
                continue;
            }
            diag::report(
                db,
                Diagnostic::warning(
                    slide.span,
                    eco_format!("the slide's field `{name}` is not printed"),
                )
                .with_hint(eco_format!(
                    "a header or footer prints it with `field(slide.{name})` in its `content`"
                )),
            );
        }
    }
}

/// The indices in `sections` of the deck's outermost sections: those of
/// its highest level (D-1638-2).
pub(crate) fn outer_sections(sections: &[DeckSection]) -> Vec<usize> {
    let top = sections.iter().map(|s| s.level).min();
    (0..sections.len())
        .filter(|&i| Some(sections[i].level) == top)
        .collect()
}

/// The number, from 1, of the outermost section ([`outer_sections`]) that
/// `slide`, the `index`th of the deck, is in; `None` for a slide before
/// the first section.
pub(crate) fn outer_section(
    sections: &[DeckSection],
    outer: &[usize],
    index: usize,
    slide: &Slide,
) -> Option<usize> {
    slide.section?;
    outer
        .iter()
        .rposition(|&i| sections[i].first <= index)
        .map(|n| n + 1)
}

/// Splits the selected tree of a build into slides (SPEC §2.1, §11.3): the
/// styled tree with every block of each slide on the slide's page master,
/// and speaker notes and what stands outside the slides left out, and the
/// slides; or `None` when no slide stands in it, a `#slide` or in a deck
/// an element a component declares a slide (D-1314-1), so the build is a
/// document of pages. A build whose `presentation` is `handout`, other
/// than the deck of the handout ([`Build::deck`]), is a document of pages
/// too, and has no slides: its tree with the page breaks of its slides
/// moved where a slide opens the deck or a deck section
/// ([`handout_breaks`]).
pub(crate) fn split(
    db: &dyn Db,
    build: Build<'_>,
    styled: &Styled,
    root: &Element,
) -> Option<(Styled, Option<Slides>)> {
    let uses = slide_uses(db, build);
    let find = find_slides(db, build, styled, root, &uses)?;
    let mut elements = HashMap::new();
    collect_elements(root, &mut HashSet::new(), &mut elements);
    let mut plan = Plan::new(db, build, styled, &elements, &find);
    plan.visit(&styled.root);
    // A handout is a document build (D-1014-6): its slides are blocks of
    // its pages, each shown as a picture of the slide that its deck lays
    // out ([`Build::deck`], SPEC §10.4).
    if is_handout(styled) && !build.deck(db) {
        let black = black_slides(db, build, &elements);
        let mut root = handout_breaks(db, styled, &plan.slides, &plan.sections, &black);
        if !black.is_empty() {
            root = without_slides(&root, &black);
        }
        return Some((
            Styled {
                root,
                ..styled.clone()
            },
            None,
        ));
    }
    // The nodes that hold section-header slides hold slides too.
    let mut holds = find.holds.clone();
    holds.extend(plan.holds_headers.iter().cloned());
    number_steps(db, &mut plan, &holds);
    unread_fields(db, build, &plan.slides, &elements, &styled.slides);
    warn_nested_areas(db, &plan.nested);

    let deck = styled
        .slides
        .deck_master(styled.value(&styled.root, "slide-master"));
    // Slides are the size of the deck's master.
    let size = deck.map_or(DEFAULT_SLIDE_SIZE, |i| styled.slides.masters[i].size);
    let slide_masters = resolve_masters(db, styled, deck, size, &mut plan.slides);
    let mut pages = PageMasters::new(db, build, styled, &elements, &plan.sections);
    let masters = place_slides(db, build, &mut plan, &slide_masters, size, &mut pages);

    let on = Rewriting {
        styled,
        holds: &holds,
        slide_of: &plan.slide_of,
        masters: &masters,
        floats: &find.floats,
        aligned: &flowing_alignment(&plan.slides),
        starts: &plan.slides.iter().map(|s| s.start).collect(),
    };
    let mut restyler = Restyler::new(db, styled);
    let root = rewrite(&styled.root, &on, &mut restyler);
    restyler.finish();
    let all = pages.styles();
    // The page the paragraph builder breaks lines for first: that of the
    // first slide's master, which the slides of its layout share.
    let page = all
        .iter()
        .find(|m| m.name.as_ref() == Some(&masters[0]) && m.first && !m.left)
        .map_or_else(|| styled.page.clone(), |m| m.page.clone());
    Some((
        Styled {
            root,
            page,
            masters: all,
            ..styled.clone()
        },
        Some(Slides {
            master: deck.map(|i| styled.slides.masters[i].name.clone()),
            size,
            slides: plan.slides.into_iter().collect(),
            sections: plan.sections.into_iter().collect(),
            handout_notes: plan.deck_notes.into_iter().collect(),
        }),
    ))
}

/// Finds the slides of a build's selected tree, whose document holds
/// `uses` of them before Select; `None` where no slide stands in it.
fn find_slides<'a>(
    db: &'a dyn Db,
    build: Build<'_>,
    styled: &Styled,
    root: &Element,
    uses: &'a SlideUses,
) -> Option<Find<'a>> {
    // A document that holds no element of the kind `slide`, and no
    // element a component declares a slide in a deck build of it, has no
    // slides (#967). Select keeps the names of the elements it changes,
    // and the only element it adds, `script-number`, is inline.
    let explicit = uses.explicit;
    let declarable = uses.unknown || !uses.declared.is_empty();
    let presentation = presentation(styled);
    // Whether the elements components declare slides may start slides: in
    // a deck, which an `auto` build is only where a `#slide` survives
    // Select, unless its target makes decks (D-1314-1).
    let declared = declarable
        && match presentation {
            Presentation::Deck => true,
            Presentation::Auto => explicit || deck_target(db, build),
            Presentation::Handout => false,
        };
    if !explicit && !declared {
        return None;
    }
    let find = |declared: bool| {
        let mut find = Find {
            db,
            project: build.project(db),
            uses,
            declared,
            starts: HashSet::new(),
            components: HashSet::new(),
            holds: HashSet::new(),
            floats: HashSet::new(),
        };
        let siblings = [Child::Element(root)];
        find.visit(&siblings, 0, &mut Vec::new(), false);
        (!find.starts.is_empty()).then_some(find)
    };
    // An `auto` build whose target makes no deck is one where a `#slide`
    // stands in the selected tree: one the variant hides does not count.
    if declared && presentation == Presentation::Auto && !deck_target(db, build) {
        find(false)?;
    }
    find(declared)
}

/// Numbers the steps of the slides of `plan` and records their controls
/// ([`Numbering`]); `holds` are the nodes that hold slides.
fn number_steps(db: &dyn Db, plan: &mut Plan<'_>, holds: &HashSet<Key>) {
    let mut numbering = Numbering {
        db,
        styled: plan.styled,
        slide_of: &plan.slide_of,
        holds,
        elements: plan.elements,
        counters: plan.slides.iter().map(|_| Counter::new()).collect(),
        slides: &mut plan.slides,
    };
    numbering.visit(&plan.styled.root, None, 1, false);
    for (slide, counter) in numbering.slides.iter_mut().zip(&numbering.counters) {
        slide.steps = counter.highest;
    }
    for (slide, &shown) in plan.slides.iter().zip(&plan.shown) {
        let message = if slide.black.ranges.is_empty() || !shown {
            continue;
        } else if slide.flat_step().is_none() {
            "every step of this slide is black, so what it holds is never shown"
        } else if slide.shows_only_when_black() {
            "something on this slide comes only on steps that are black, so it is never shown"
        } else {
            continue;
        };
        diag::report(
            db,
            Diagnostic::warning(slide.span, message)
                .with_code("black-slide")
                .with_hint(
                    "show it on a step after the black one: after `#blackout(\"1\")`, write \
                     `#pause` or `#uncover(\"2-\")[..]`",
                ),
        );
    }
}

/// Warns of the elements that ask for an area where none is given
/// ([`Plan::nested`]).
fn warn_nested_areas(db: &dyn Db, nested: &[Span]) {
    for &span in nested {
        diag::report(
            db,
            Diagnostic::warning(
                span,
                "`slide-area` has no effect inside another element of the slide",
            )
            .with_hint("only a block at the top of a slide stands in an area of its layout"),
        );
    }
}

/// Finds each slide's slide master (SPEC §11.3, D-1014-2), as an index in
/// [`SlideSheet::masters`], and records its name on the slide: the one its
/// `slide-master` names, else the deck's, `deck`, whose slides are of the
/// size `size`.
fn resolve_masters(
    db: &dyn Db,
    styled: &Styled,
    deck: Option<usize>,
    size: Size,
    slides: &mut [Slide],
) -> Vec<Option<usize>> {
    let sheet = &styled.slides;
    // Each name that no master has is warned of once, where it is first
    // met: on `doc`, which the slides inherit it from, or on a slide.
    let mut unknown: HashSet<EcoString> = HashSet::new();
    if let Some(folio_component::Value::Str(name)) = styled.value(&styled.root, "slide-master")
        && sheet.named(name).is_none()
        && unknown.insert(name.clone())
    {
        diag::report(db, undefined_master(styled.root.span, name));
    }
    let mut sized = HashSet::new();
    let mut master_of = |slide: &Slide| {
        let Some(name) = &slide.master else {
            return deck;
        };
        let Some(found) = sheet.named(name) else {
            if unknown.insert(name.clone()) {
                diag::report(db, undefined_master(slide.span, name));
            }
            return deck;
        };
        let master = &sheet.masters[found];
        if master.size != size && sized.insert(found) {
            diag::report(
                db,
                Diagnostic::warning(
                    slide.span,
                    eco_format!(
                        "the slide master `{}` has another `slide-size` than the deck's, \
                         so its slides are the deck's size",
                        master.name
                    ),
                )
                .with_hint("a deck's slides are one size, its own slide master's (SPEC §11.3)"),
            );
        }
        Some(found)
    };
    slides
        .iter_mut()
        .map(|slide| {
            let master = master_of(slide);
            slide.master = master.map(|i| sheet.masters[i].name.clone());
            master
        })
        .collect()
}

/// Gives each slide of `plan` its layout's areas and its page master, by
/// its slide master, in `slide_masters`, its layout (SPEC §11.3), its
/// background, tokens and deck section: the masters' names, slide by
/// slide, which `pages` makes. The names alternate between the slides that
/// show something, so that one that shows nothing does not join the slides
/// around it on one page.
fn place_slides(
    db: &dyn Db,
    build: Build<'_>,
    plan: &mut Plan<'_>,
    slide_masters: &[Option<usize>],
    size: Size,
    pages: &mut PageMasters<'_>,
) -> Vec<EcoString> {
    let sheet = &plan.styled.slides;
    let headers: HashSet<usize> = plan.sections.iter().filter_map(|s| s.slide).collect();
    let outer = outer_sections(&plan.sections);
    let mut unknown_areas = HashSet::new();
    let mut masters = Vec::with_capacity(plan.slides.len());
    let mut odd = false;
    for (i, slide) in plan.slides.iter_mut().enumerate() {
        let layout = layout_of(db, sheet, slide);
        // A section-header slide holds its title alone, which flows.
        if !headers.contains(&i) {
            let of = layout.map(|l| &sheet.layouts[l]);
            place_blocks(
                db,
                build,
                slide,
                of,
                size,
                &plan.asks[i],
                &mut unknown_areas,
            );
        }
        let master = slide_masters[i];
        let base = master_name(master, layout, odd);
        let filled = pages.filled(base, slide, master.map(|m| &sheet.masters[m]));
        let section = outer_section(&plan.sections, &outer, i, slide);
        masters.push(pages.scoped(filled, slide, section));
        if plan.shown[i] {
            odd = !odd;
        }
    }
    // A slide that shows nothing shares the page of the next that does, so
    // it takes that slide's master, whatever tokens, section or background
    // either has.
    let mut next: Option<EcoString> = None;
    for (master, &shown) in masters.iter_mut().zip(&plan.shown).rev() {
        if shown {
            next = Some(master.clone());
        } else if let Some(next) = &next {
            *master = next.clone();
        }
    }
    masters
}

/// The layout of a slide, as an index in [`SlideSheet::layouts`]: the one
/// it asks for, or the first; `None` where the stylesheets define none.
fn layout_of(db: &dyn Db, sheet: &SlideSheet, slide: &Slide) -> Option<usize> {
    let first = (!sheet.layouts.is_empty()).then_some(0);
    let Some(name) = &slide.layout else {
        return first;
    };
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
    found.or(first)
}

/// Records where the content of a slide on `layout` stands: the areas its
/// blocks `asks` stand in ([`slide_areas`]), and the alignment of its
/// body.
fn place_blocks(
    db: &dyn Db,
    build: Build<'_>,
    slide: &mut Slide,
    layout: Option<&SlideLayout>,
    size: Size,
    asks: &[Ask],
    unknown_areas: &mut HashSet<(EcoString, EcoString)>,
) {
    // The other areas take the slide's own value, not the body's (#2027).
    slide.areas = slide_areas(
        db,
        build,
        layout,
        size,
        asks,
        slide.title,
        slide.align_content,
        unknown_areas,
    )
    .map(Arc::new);
    if let Some(align) = layout.and_then(|l| l.area("body")).and_then(|a| a.align) {
        slide.align_content = align;
    }
    // A body in a row stands as the row does.
    if let Some(areas) = &slide.areas
        && let Some(body) = areas.body().map(|body| &areas.areas[body])
        && body.row.is_some()
    {
        slide.align_content = body.align;
    }
}

/// Where the content that flows on each slide stands, by the slide's
/// element. The areas align their own content (D-1640-1): what flows on
/// such a slide is aligned only where no `body` area holds it.
fn flowing_alignment(slides: &[Slide]) -> HashMap<Location, AlignContent> {
    slides
        .iter()
        .map(|slide| {
            let placed = slide.areas.as_ref().is_some_and(|a| a.body().is_some());
            let align = if placed {
                AlignContent::Start
            } else {
                slide.align_content
            };
            (slide.start, align)
        })
        .collect()
}

/// The page masters that the slides of a build need beside those of their
/// slide masters and layouts ([`slide_masters`]): the same pages with a
/// slide's own background, tokens or deck section, each made once.
struct PageMasters<'a> {
    db: &'a dyn Db,
    build: Build<'a>,
    styled: &'a Styled,
    /// The slide backgrounds other than their masters'.
    backgrounds: Vec<folio_component::Color>,
    /// The page masters the backgrounds fill: their names, the names of
    /// those they are made from, and the backgrounds.
    filled: Vec<(EcoString, EcoString, folio_component::Color)>,
    /// The token scopes of the slides that set tokens.
    scopes: Vec<Arc<crate::style::TokenScope>>,
    /// The page masters made again in a slide's tokens or for its deck
    /// section (D-1638-1, D-1638-2).
    scoped: Vec<ScopedPage>,
    /// The titles of the deck's outermost sections, where each slide's
    /// backdrop is told its section (D-1638-2): where the slides' masters
    /// draw backdrops and the deck has sections.
    sections: Option<EcoVec<EcoString>>,
}

/// A page master of [`PageMasters::scoped`].
struct ScopedPage {
    name: EcoString,
    /// The name of the page master it is made from.
    base: EcoString,
    tokens: Option<Arc<crate::style::TokenScope>>,
    /// The number of its slides' outermost section.
    section: Option<usize>,
}

impl<'a> PageMasters<'a> {
    fn new(
        db: &'a dyn Db,
        build: Build<'a>,
        styled: &'a Styled,
        elements: &HashMap<Location, &Element>,
        sections: &[DeckSection],
    ) -> Self {
        let backdrop = crate::style::builtin_id_of("backdrop");
        let on_page = !sections.is_empty()
            && slide_masters(db, build).iter().any(|m| {
                matches!(
                    m.page.get(&styled.properties, backdrop),
                    crate::style::Computed::Template(_)
                )
            });
        Self {
            db,
            build,
            styled,
            backgrounds: Vec::new(),
            filled: Vec::new(),
            scopes: Vec::new(),
            scoped: Vec::new(),
            sections: on_page.then(|| section_titles(db, build, elements, sections)),
        }
    }

    /// The name of the page master `base` with the background of `slide`,
    /// where it has one other than that of its slide master, `master`
    /// (`slide-background`, SPEC §11.3).
    fn filled(
        &mut self,
        base: EcoString,
        slide: &Slide,
        master: Option<&SlideMaster>,
    ) -> EcoString {
        let own = master.and_then(SlideMaster::background);
        let Some(color) = slide.background.filter(|&color| Some(color) != own) else {
            return base;
        };
        let name = eco_format!("{base}-b{}", index_in(&mut self.backgrounds, &color));
        if !self.filled.iter().any(|(n, ..)| *n == name) {
            self.filled.push((name.clone(), base, color));
        }
        name
    }

    /// The name of the page master `base` for a slide in the outermost
    /// section `section`: a slide that sets tokens has its furniture styled
    /// in them (D-1638-1), and a slide in a deck section its backdrop told
    /// the section (D-1638-2).
    fn scoped(&mut self, base: EcoString, slide: &Slide, section: Option<usize>) -> EcoString {
        let section = section.filter(|_| self.sections.is_some());
        let mut name = base.clone();
        if let Some(tokens) = &slide.scope {
            name.push_str(&eco_format!("-t{}", index_in(&mut self.scopes, tokens)));
        }
        if self.sections.is_some() {
            name.push_str(&eco_format!("-s{}", section.unwrap_or(0)));
        }
        if name != base && !self.scoped.iter().any(|page| page.name == name) {
            self.scoped.push(ScopedPage {
                name: name.clone(),
                base,
                tokens: slide.scope.clone(),
                section,
            });
        }
        name
    }

    /// The page masters of the build with those of its slides.
    fn styles(&self) -> EcoVec<MasterStyle> {
        let made = slide_masters(self.db, self.build);
        let mut all = self.styled.masters.clone();
        all.extend(made.iter().cloned());
        // The page masters of the slides with backgrounds of their own:
        // those of their slide master and layout, filled with it.
        for (name, base, color) in &self.filled {
            for master in made.iter().filter(|m| m.name.as_ref() == Some(base)) {
                all.push(MasterStyle {
                    name: Some(name.clone()),
                    background: Some(*color),
                    ..master.clone()
                });
            }
        }
        let titles = self.sections.clone().unwrap_or_default();
        let mut requests = Vec::new();
        for page in &self.scoped {
            let bases = all.iter().filter(|m| m.name.as_ref() == Some(&page.base));
            requests.extend(bases.map(|master| crate::style::ScopedMaster {
                name: page.name.clone(),
                master,
                scope: page.tokens.clone(),
                section: page.section,
                sections: titles.clone(),
            }));
        }
        let scoped = crate::style::scoped_masters(self.db, self.build, self.styled, &requests);
        all.extend(scoped);
        all
    }
}

/// The index of `item` in `items`, which it joins where it is not there.
fn index_in<T: Clone + PartialEq>(items: &mut Vec<T>, item: &T) -> usize {
    items.iter().position(|i| i == item).unwrap_or_else(|| {
        items.push(item.clone());
        items.len() - 1
    })
}

/// The titles of the outermost of a deck's sections ([`outer_sections`]),
/// as text on one line.
fn section_titles(
    db: &dyn Db,
    build: Build<'_>,
    elements: &HashMap<Location, &Element>,
    sections: &[DeckSection],
) -> EcoVec<EcoString> {
    outer_sections(sections)
        .into_iter()
        .map(|i| {
            let heading = sections[i].heading;
            let text = match elements.get(&heading).and_then(|h| h.field("body")) {
                Some(crate::eval::Value::Content(body)) => {
                    let at = crate::style::TextPlace::new(heading, "body");
                    body.shown_text(crate::style::languages(db, build), &at)
                }
                _ => EcoString::new(),
            };
            let words: Vec<&str> = text.split_whitespace().collect();
            EcoString::from(words.join(" "))
        })
        .collect()
}

/// The `#slide` elements of a handout whose every step is black, which it
/// leaves out (SPEC §10.4), as its deck numbers them.
fn black_slides(
    db: &dyn Db,
    build: Build<'_>,
    elements: &HashMap<Location, &Element>,
) -> HashSet<Location> {
    let blackout = |element: &&Element| crate::model::is_blackout(&element.name);
    if !elements.values().any(blackout) {
        return HashSet::new();
    }
    let deck = crate::pipeline::sequence(db, build.base(db).deck_of_handout(db)).as_ref();
    let slides = deck.and_then(|sequenced| sequenced.slides.as_ref());
    let slides = slides.into_iter().flat_map(|slides| &slides.slides);
    slides
        .filter(|slide| slide.flat_step().is_none())
        .map(|slide| slide.start)
        .collect()
}

/// `node` without the slides at `left_out`.
fn without_slides(node: &StyledNode, left_out: &HashSet<Location>) -> StyledNode {
    let children = node.children.iter();
    let children = children.filter(|child| {
        !(matches!(&child.name, NodeName::Element(name)
            if name.namespace.is_none() && name.name.as_str() == "slide")
            && left_out.contains(&child.location))
    });
    StyledNode {
        children: children
            .map(|child| without_slides(child, left_out))
            .collect(),
        ..node.clone()
    }
}

/// The styled tree of a handout (SPEC §10.4) with the page break of each
/// slide that opens the deck or a deck section moved: the slide follows
/// the document's title and the deck's introduction, or its section's
/// heading and opening text, on their page, and the heading of the first
/// of the sections it opens takes the page break the slide asks for, so
/// that a heading does not stand alone at the foot of a page; before the
/// deck's first slide, no heading does.
fn handout_breaks(
    db: &dyn Db,
    styled: &Styled,
    slides: &[Slide],
    sections: &[DeckSection],
    black: &HashSet<Location>,
) -> StyledNode {
    // What to restyle: each heading by the slide whose break it takes,
    // and each slide whose break moves or goes.
    let mut takes: HashMap<Location, Location> = HashMap::new();
    let mut opens: HashSet<Location> = HashSet::new();
    let shown = |slide: &&Slide| !black.contains(&slide.start);
    if let Some(first) = slides.iter().find(shown)
        && first.section.is_none()
    {
        opens.insert(first.start);
    }
    for section in sections {
        // A section-header slide is the heading itself (§11.3): the slide
        // after it is the section's first picture.
        let first = section.first + usize::from(section.slide.is_some());
        let Some(slide) = slides.iter().skip(first).find(shown) else {
            continue;
        };
        // The first of the headings that stand before the slide takes
        // its break.
        if opens.contains(&slide.start) {
            continue;
        }
        // Before the deck's first slide, the section's heading follows
        // the document's title and the deck's introduction on their page,
        // as the slide does.
        if slides.iter().take(section.first).any(|s| shown(&s)) {
            takes.insert(section.heading, slide.start);
        }
        opens.insert(slide.start);
    }
    if opens.is_empty() {
        return styled.root.clone();
    }
    let page_break = |node: &StyledNode| {
        !matches!(
            styled.value(node, "break-before"),
            None | Some(folio_component::Value::Auto)
        ) && !matches!(
            styled.value(node, "break-before"),
            Some(folio_component::Value::Keyword(k)) if k.as_str() == "column"
        )
    };
    let mut slide_styles: HashMap<Location, &StyledNode> = HashMap::new();
    for node in styled.nodes() {
        if matches!(node.name, NodeName::Element(_)) && opens.contains(&node.location) {
            slide_styles.insert(node.location, node);
        }
    }
    let mut restyler = Restyler::new(db, styled);
    let root = restyle_breaks(
        &styled.root,
        &takes,
        &slide_styles,
        &page_break,
        &mut restyler,
    )
    .unwrap_or_else(|| styled.root.clone());
    restyler.finish();
    root
}

/// `node` with the page breaks of [`handout_breaks`]: a heading in `takes`
/// with the break of its slide, where that is a page break, and a slide
/// in `slides` with none; `None` where nothing in it changes, so that the
/// subtrees it leaves are shared, not copied.
fn restyle_breaks(
    node: &StyledNode,
    takes: &HashMap<Location, Location>,
    slides: &HashMap<Location, &StyledNode>,
    page_break: &dyn Fn(&StyledNode) -> bool,
    restyler: &mut Restyler<'_>,
) -> Option<StyledNode> {
    let element = matches!(node.name, NodeName::Element(_));
    let style = if !element {
        None
    } else if let Some(slide) = takes.get(&node.location).and_then(|s| slides.get(s)) {
        page_break(slide).then(|| restyler.break_of(&node.style, &slide.style))
    } else if slides.contains_key(&node.location) && page_break(node) {
        Some(restyler.no_break(&node.style))
    } else {
        None
    };
    let mut children: Option<EcoVec<StyledNode>> = None;
    for (i, child) in node.children.iter().enumerate() {
        if let Some(changed) = restyle_breaks(child, takes, slides, page_break, restyler) {
            children
                .get_or_insert_with(|| node.children.clone())
                .make_mut()[i] = changed;
        }
    }
    if style.is_none() && children.is_none() {
        return None;
    }
    Some(StyledNode {
        style: style.unwrap_or_else(|| node.style.clone()),
        children: children.unwrap_or_else(|| node.children.clone()),
        ..node.clone()
    })
}

/// What a build makes of a document with slides (SPEC §11.3, D-1014-6,
/// D-1314-1): the computed `presentation` of its `doc` element. The
/// elements components declare slides start slides only in a deck: in
/// every build under `deck`, and under `auto` in a PowerPoint or live
/// build and in a build where a `#slide` survives Select. A handout and
/// its deck show `#slide`s alone, so a paper's handout is the paper.
#[derive(Debug, Copy, Clone, Eq, PartialEq)]
enum Presentation {
    /// `auto`: a deck where the document has a `#slide`, and otherwise, in
    /// a PowerPoint or live build, a deck of the elements components
    /// declare slides; a document of pages elsewhere.
    Auto,
    /// `deck`: a deck in every target.
    Deck,
    /// `handout`: a document of pages, each `#slide` a picture.
    Handout,
}

/// The `presentation` of a build whose styled tree is `styled`.
fn presentation(styled: &Styled) -> Presentation {
    match styled.value(&styled.root, "presentation") {
        Some(folio_component::Value::Keyword(k)) if k.as_str() == "deck" => Presentation::Deck,
        Some(folio_component::Value::Keyword(k)) if k.as_str() == "handout" => {
            Presentation::Handout
        }
        _ => Presentation::Auto,
    }
}

/// Whether a build's target makes a deck of a document whatever it holds
/// (SPEC §11.3, D-1314-1): PowerPoint and live do; PDF and DOCX make a
/// document of pages of a document without `#slide` under `auto`.
fn deck_target(db: &dyn Db, build: Build<'_>) -> bool {
    matches!(
        build.target(db),
        folio_component::Target::Pptx | folio_component::Target::Live
    )
}

/// What a build's document holds of slides, before Select (D-1314-1).
#[derive(Debug, Clone, Default, Eq, PartialEq)]
struct SlideUses {
    /// Whether it holds an element of the kind `slide`, or could not be
    /// built.
    explicit: bool,
    /// The elements it holds that components declare slides.
    declared: HashSet<folio_component::QualifiedName>,
    /// Whether it could not be built, so that any element a component
    /// declares a slide may be one.
    unknown: bool,
}

impl SlideUses {
    /// Whether an element is one a component declares a slide.
    fn declares(
        &self,
        db: &dyn Db,
        project: Project,
        name: &folio_component::QualifiedName,
    ) -> bool {
        if self.unknown {
            starts_slide(db, project, name)
        } else {
            self.declared.contains(name)
        }
    }
}

/// What a build's document holds of slides, before Select.
fn slide_uses(db: &dyn Db, build: Build<'_>) -> SlideUses {
    let project = build.project(db);
    let Some(uses) = crate::model::uses(
        db,
        project,
        build.variant(db).clone(),
        build.version(db).clone(),
    ) else {
        return SlideUses {
            explicit: true,
            declared: HashSet::new(),
            unknown: true,
        };
    };
    let explicit = uses.names.iter().any(|name| {
        crate::model::schema(db, project, name).map(|schema| schema.kind)
            == Some(ElementKind::Slide)
    });
    let declared = uses
        .names
        .iter()
        .filter(|name| starts_slide(db, project, name))
        .cloned()
        .collect();
    SlideUses {
        explicit,
        declared,
        unknown: false,
    }
}

/// Whether a build whose `doc` element's `presentation` is `auto` may be
/// a deck (SPEC §11.3, D-1314-1), for the style stage, which styles a
/// deck's text by its slide master's placeholders before Sequence finds
/// its slides: where its target makes decks, whatever its document
/// holds, or its document holds a `#slide`. A `#slide` the variant hides
/// counts, as Select comes after Style.
#[salsa::tracked]
pub(crate) fn auto_deck<'db>(db: &'db dyn Db, build: Build<'db>) -> bool {
    deck_target(db, build) || slide_uses(db, build).explicit
}

/// Whether a component declares the element of a name a slide (SPEC §3.2,
/// D-1314-1).
pub fn starts_slide(db: &dyn Db, project: Project, name: &folio_component::QualifiedName) -> bool {
    let Some(namespace) = &name.namespace else {
        return false;
    };
    component_host(db, project)
        .as_ref()
        .and_then(|host| {
            host.components()
                .find(|c| &c.manifest.namespace() == namespace)
        })
        .is_some_and(|c| c.starts_slide(name.name.as_str()))
}

/// Whether a build whose styled tree is `styled` makes a handout (SPEC
/// §10.4, D-1014-6): whether `presentation` is `handout` on its `doc`.
/// The styled tree's form of [`crate::variants::select::is_handout`].
pub fn is_handout(styled: &Styled) -> bool {
    crate::variants::select::is_handout(&styled.properties, &styled.root)
}

/// The slide master a slide's node names by its computed `slide-master`
/// (SPEC §11.3), if it names one.
fn slide_master(styled: &Styled, node: &StyledNode) -> Option<EcoString> {
    match styled.value(node, "slide-master") {
        Some(folio_component::Value::Str(name)) => Some(name.clone()),
        _ => None,
    }
}

/// The tokens a slide's node sets for its subtree, where they are not the
/// document's (D-1638-1).
fn slide_scope(styled: &Styled, node: &StyledNode) -> Option<Arc<crate::style::TokenScope>> {
    let scope = node.style.tokens()?;
    (styled.root.style.tokens() != Some(scope)).then(|| scope.clone())
}

/// A slide's own background: its node's computed `slide-background`
/// (SPEC §11.3), if it is a colour.
fn slide_background(styled: &Styled, node: &StyledNode) -> Option<folio_component::Color> {
    match styled.value(node, "slide-background") {
        Some(folio_component::Value::Color(color)) => Some(*color),
        _ => None,
    }
}

/// The warning that a `slide-master` names no master the stylesheets
/// define.
fn undefined_master(span: Span, name: &str) -> Diagnostic {
    Diagnostic::warning(span, eco_format!("no slide master `{name}` is defined")).with_hint(
        "a stylesheet defines a master as `slide-master \"Name\" { .. }`; the slide takes \
             the deck's master",
    )
}

impl Slide {
    /// The steps a speaker note holds on, or `None` where it holds on all.
    pub fn steps_of_note(&self, note: Location) -> Option<&super::steps::StepSet> {
        self.note_steps
            .iter()
            .find_map(|(location, steps)| (*location == note).then_some(steps))
    }

    /// Whether step `step` is black (`#blackout`).
    pub fn is_black(&self, step: u32) -> bool {
        self.black.contains(step)
    }

    /// The step a handout and a flattened slide show (SPEC §10.4): the last
    /// that is not black, or `None` where all are.
    pub fn flat_step(&self) -> Option<u32> {
        (1..=self.steps.max(1))
            .rev()
            .find(|step| !self.is_black(*step))
    }

    /// The step whose content stands in for that of step `step` where that is
    /// black: the nearest before it that is not, or else after it. `None`
    /// where all are black.
    pub fn lit_step(&self, step: u32) -> Option<u32> {
        let lit = |step: &u32| !self.is_black(*step);
        let before = (1..=step).rev().find(lit);
        before.or_else(|| (step + 1..=self.steps.max(1)).find(lit))
    }

    /// Whether something on it is in view on black steps alone.
    fn shows_only_when_black(&self) -> bool {
        // What no step of `steps` shows.
        let gone = |black: bool| {
            let steps = (1..=self.steps).filter(|step| self.is_black(*step) == black);
            steps
                .map(|step| {
                    let state = self.state(step);
                    // A `#pause` inside a paragraph may have no text after it.
                    let gone = state.absent.into_iter().chain(state.hidden);
                    gone.collect::<HashSet<Location>>()
                })
                .reduce(|a, b| a.intersection(&b).copied().collect())
                .unwrap_or_default()
        };
        let dark = gone(true);
        gone(false).iter().any(|at| !dark.contains(at))
    }

    /// Whether it holds nothing that a page shows, a black screen among it:
    /// it is no slide then.
    pub fn is_empty(&self) -> bool {
        self.blocks.is_empty()
            && self.title.is_none()
            && self.pictures.is_empty()
            && self.black.ranges.is_empty()
    }

    /// What step `step` of the slide leaves out, hides and emphasises
    /// (SPEC §10.1): each with all it holds.
    pub fn state(&self, step: u32) -> StepState {
        let mut state = StepState::default();
        let last = self.last_step();
        // A moment shows the last step as its elements then have it.
        let moment = step.checked_sub(last + 1);
        state.hidden.extend(match moment {
            None => &self.start_hidden,
            Some(n) => match self.moments.get(n as usize) {
                Some(moment) => &moment.hidden,
                None => &self.start_hidden,
            },
        });
        let step = step.min(last);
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
    /// (SPEC §10.4): every slide of the deck of a handout, and elsewhere
    /// where `animation` is `flatten` on the `doc` element of `styled`, the
    /// sequenced tree, or on the `#slide` element that is the slide.
    pub fn flattened(&self, styled: &Styled) -> Vec<bool> {
        // The slides of a handout show at their last step (§10.4).
        if is_handout(styled) {
            return vec![true; self.slides.len()];
        }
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
            .map(|slide| whole || starts.get(&slide.start).is_some_and(|node| flatten(node)))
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
    /// The nodes that hold slides, which are on none.
    holds: &'a HashSet<Key>,
    elements: &'a HashMap<Location, &'a Element>,
    counters: Vec<Counter>,
    slides: &'a mut Vec<Slide>,
}

impl Numbering<'_> {
    /// Visits a node on slide `slide` (`None` off slides), whose parent on
    /// the same slide is visible from step `from`; `revealed` where its
    /// parent is a list whose items are revealed.
    fn visit(&mut self, node: &StyledNode, slide: Option<usize>, from: u32, revealed: bool) {
        let key = (node.location, node.name.clone());
        // A node that holds slides is on none: only its slides are visited.
        if self.holds.contains(&key) {
            for child in &node.children {
                if self
                    .slide_of
                    .contains_key(&(child.location, child.name.clone()))
                {
                    self.visit(child, None, 1, false);
                }
            }
            return;
        }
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
        let builtin = name.namespace.is_none();
        let element = self.elements.get(&node.location).copied();
        // Speaker notes are not on the slide's pages, but those of some
        // steps name them, as a control does, so that they can move on while
        // the slide stays as it is.
        if role(self.styled, node) == Some(SlideRole::Notes) {
            self.note(s, node, element);
            return;
        }
        if crate::model::is_blackout(name) {
            let on = match element.and_then(|e| e.field("on")) {
                Some(crate::eval::Value::Str(text)) => text.clone(),
                _ => "1-".into(),
            };
            match self.counters[s].resolve(&on) {
                Ok(steps) => self.slides[s].black.ranges.extend(steps.ranges),
                Err(message) => diag::report(self.db, Diagnostic::error(node.span, message)),
            }
            return;
        }
        if builtin && name.name.as_str() == "pause" {
            let step = self.counters[s].pause();
            self.record(s, node, ControlKind::Pause, steps_from(step));
            return;
        }
        // A step that a field of a component's element names, such as a
        // view that a 3D drawing turns to, is one of its slide (D-2269-1).
        if let Some(element) = element {
            let counter = &mut self.counters[s];
            crate::runtime::nested_starts(element, &mut |_, start| {
                if let crate::runtime::StartSite::Step(step) = start {
                    counter.highest = counter.highest.max(step);
                }
            });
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

    /// Numbers the steps of a speaker note on slide `slide`: those of a
    /// `#speaker`'s `on`, or of any note's `steps:`.
    fn note(&mut self, slide: usize, node: &StyledNode, element: Option<&Element>) {
        let Some(element) = element else { return };
        let on = match crate::model::is_speaker(&element.name) {
            // One without notes is an error of its own.
            true if element.field(folio_component::BODY).is_none() => return,
            true => element.field("on"),
            false => None,
        };
        let Some(crate::eval::Value::Str(text)) = on.or_else(|| element.field("steps")) else {
            return;
        };
        match self.counters[slide].resolve(text) {
            Ok(steps) => self.slides[slide].note_steps.push((node.location, steps)),
            Err(message) => diag::report(self.db, Diagnostic::error(node.span, message)),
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

/// A node of the styled tree by what pairs it with the document tree: its
/// location and its name, which tells an element from its parts.
type Key = (Location, NodeName);

/// Finds the slides of the document tree and the nodes that hold them.
struct Find<'a> {
    db: &'a dyn Db,
    project: Project,
    /// The elements the document holds that components declare slides.
    uses: &'a SlideUses,
    /// Whether the elements components declare slides start slides
    /// ([`Presentation`]).
    declared: bool,
    /// The slides: the elements of the kind `slide` inside no other, and
    /// where [`Find::declared`], the elements components declare slides
    /// inside no slide.
    starts: HashSet<Key>,
    /// The slides of [`Find::starts`] that are elements components declare
    /// slides, which are blocks of their slides themselves.
    components: HashSet<Key>,
    /// The nodes that hold a slide, below themselves.
    holds: HashSet<Key>,
    /// The floats on slides, which slides set where they are written.
    floats: HashSet<Location>,
}

impl Find<'_> {
    /// Visits child `i` of `siblings`, below the nodes `above`, inside a
    /// slide when `inside`: nothing there is another slide, but its floats
    /// are found.
    fn visit(&mut self, siblings: &[Child<'_>], i: usize, above: &mut Vec<Key>, inside: bool) {
        let child = siblings[i];
        let mut inside = inside;
        let key = match child {
            Child::Element(element) => {
                let name = NodeName::Element(element.name.clone());
                let kind = crate::model::schema(self.db, self.project, &element.name)
                    .map(|schema| schema.kind);
                if inside && kind == Some(ElementKind::Float) {
                    self.floats.insert(element.location);
                }
                let key = (element.location, name);
                // A slide inside another is part of it, whichever starts
                // it (D-1314-1).
                let declared = !inside
                    && self.declared
                    && kind == Some(ElementKind::Block)
                    && self.uses.declares(self.db, self.project, &element.name);
                if (kind == Some(ElementKind::Slide) || declared) && !inside && !above.is_empty() {
                    self.holds.extend(above.iter().cloned());
                    self.starts.insert(key.clone());
                    if declared {
                        self.components.insert(key.clone());
                    }
                    inside = true;
                }
                // Inline content, floats and notes hold no slide. Content
                // for some variants holds blocks where it stands as a
                // block (SPEC §6.2), and the slides among them (#1687).
                let block = matches!(kind, Some(ElementKind::Block | ElementKind::Slide))
                    || element.kind == ElementKind::Block;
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

/// Whose handout notes the blocks outside the slides are, at a point of
/// the walk (D-1014-5).
#[derive(Debug, Copy, Clone)]
enum Owner {
    /// The deck's: no slide and no deck section precedes them.
    Deck,
    /// A deck section's, by its index: no slide of it precedes them.
    Section(usize),
    /// A slide's, by its index.
    Slide(usize),
}

/// Plans the slides of a styled tree in document order: which slide each
/// node is on, and the deck sections and handout notes between them.
struct Plan<'a> {
    styled: &'a Styled,
    elements: &'a HashMap<Location, &'a Element>,
    starts: &'a HashSet<Key>,
    /// The slides that are elements components declare slides.
    components: &'a HashSet<Key>,
    holds: &'a HashSet<Key>,
    /// The floats on slides ([`Find::floats`]).
    floats: &'a HashSet<Location>,
    slides: Vec<Slide>,
    sections: Vec<DeckSection>,
    deck_notes: Vec<Location>,
    /// Whose handout notes the next block outside the slides is.
    owner: Owner,
    /// The slide of each slide and of each node that holds one: for the
    /// latter, its first slide's.
    slide_of: HashMap<Key, usize>,
    /// Whether each slide shows anything on its pages.
    shown: Vec<bool>,
    /// The nodes above the one visited, outermost first.
    above: Vec<Key>,
    /// The nodes that hold a section-header slide, which hold slides as
    /// those of [`Plan::holds`] do.
    holds_headers: HashSet<Key>,
    /// The blocks of each slide an area of its layout may hold.
    asks: Vec<Vec<Ask>>,
    /// The elements that ask for an area inside a block of their slide,
    /// where none is given.
    nested: Vec<Span>,
    /// The layout containers of the components in use.
    containers: Containers,
}

/// A block of a slide that an area of its layout may hold.
#[derive(Debug, Clone)]
struct Ask {
    location: Location,
    span: Span,
    /// The area its `slide-area` names, if it names one.
    area: Option<EcoString>,
    /// What it is on the slide.
    role: Option<SlideRole>,
    /// Whether it is at the top of the slide, not in a step control there.
    top: bool,
    /// What a step control holds, where all of it asks for an area or is a
    /// picture: each block's `slide-area`, and whether it is a picture.
    /// Empty otherwise.
    holds: Vec<(Option<EcoString>, bool)>,
    /// Whether it holds an image.
    image: bool,
}

impl<'a> Plan<'a> {
    /// A plan of the slides that `find` found, before its walk.
    fn new(
        db: &dyn Db,
        build: Build<'_>,
        styled: &'a Styled,
        elements: &'a HashMap<Location, &'a Element>,
        find: &'a Find<'_>,
    ) -> Self {
        let host = component_host(db, build.project(db));
        Self {
            styled,
            elements,
            starts: &find.starts,
            components: &find.components,
            holds: &find.holds,
            floats: &find.floats,
            slides: Vec::new(),
            sections: Vec::new(),
            deck_notes: Vec::new(),
            owner: Owner::Deck,
            slide_of: HashMap::new(),
            shown: Vec::new(),
            above: Vec::new(),
            holds_headers: HashSet::new(),
            asks: Vec::new(),
            nested: Vec::new(),
            containers: Containers::new(host.as_ref(), styled, build.target(db)),
        }
    }

    /// Plans a node and what it holds.
    fn visit(&mut self, node: &StyledNode) {
        let key = (node.location, node.name.clone());
        if self.holds.contains(&key) {
            let first = self.slides.len();
            self.above.push(key.clone());
            for child in &node.children {
                self.visit(child);
            }
            self.above.pop();
            self.slide_of.insert(key, first);
            return;
        }
        if self.starts.contains(&key) {
            let index = self.slides.len();
            // A `#slide` holds its blocks; an element a component declares
            // a slide is the slide's block itself (D-1314-1).
            let blocks = if self.components.contains(&key) {
                EcoVec::from([node.location])
            } else {
                top_blocks(self.styled, node)
            };
            self.slides.push(Slide {
                start: node.location,
                span: node.span,
                blocks,
                layout: None,
                title: None,
                pictures: EcoVec::new(),
                notes: EcoVec::new(),
                note_steps: EcoVec::new(),
                black: Default::default(),
                handout_notes: EcoVec::new(),
                section: self.sections.len().checked_sub(1),
                steps: 1,
                moments: EcoVec::new(),
                start_hidden: EcoVec::new(),
                controls: EcoVec::new(),
                transition: None,
                master: slide_master(self.styled, node),
                background: slide_background(self.styled, node),
                scope: slide_scope(self.styled, node),
                align_content: AlignContent::of(&node.style, &self.styled.properties)
                    .or_else(|| AlignContent::of(&self.styled.root.style, &self.styled.properties))
                    .unwrap_or_default(),
                areas: None,
            });
            self.roles(node, index);
            // The slide's title is known now.
            let mut asks = Vec::new();
            self.ask(node, true, &mut asks);
            self.asks.push(asks);
            // What a slide's pages show: anything other than speaker notes.
            self.shown.push(
                node.children
                    .iter()
                    .any(|child| !off_pages(self.styled, child)),
            );
            self.slide_of.insert(key, index);
            self.owner = Owner::Slide(index);
            return;
        }
        // Outside the slides: a heading starts a deck section, a section
        // the model made of one is looked into, and any other element is
        // a handout note. A part, such as the document's title, is left
        // out with the node it belongs to.
        let NodeName::Element(name) = &node.name else {
            return;
        };
        let builtin = name.namespace.is_none();
        if builtin && name.name.as_str() == "heading" {
            let level = match self
                .elements
                .get(&node.location)
                .and_then(|e| e.field("level"))
            {
                Some(crate::eval::Value::Int(level)) => *level,
                _ => 1,
            };
            let holder = self
                .above
                .last()
                .filter(|(_, parent)| {
                    matches!(parent, NodeName::Element(n)
                        if n.namespace.is_none() && n.name.as_str() == "section")
                })
                .map(|(location, _)| *location);
            let section = self.sections.len();
            // A heading whose `slide-layout` is set is a slide of its own,
            // its section's first (SPEC §11.3).
            let layout = match self.styled.value(node, "slide-layout") {
                Some(folio_component::Value::Str(name)) => Some(name.clone()),
                _ => None,
            };
            let header = layout.is_some();
            self.sections.push(DeckSection {
                heading: node.location,
                span: node.span,
                level,
                first: self.slides.len(),
                slide: header.then_some(self.slides.len()),
                holder,
                handout_notes: EcoVec::new(),
            });
            self.owner = Owner::Section(section);
            if header {
                let index = self.slides.len();
                self.slides.push(Slide {
                    start: node.location,
                    span: node.span,
                    blocks: EcoVec::from([node.location]),
                    layout,
                    title: Some(node.location),
                    pictures: EcoVec::new(),
                    notes: EcoVec::new(),
                    note_steps: EcoVec::new(),
                    black: Default::default(),
                    handout_notes: EcoVec::new(),
                    section: Some(section),
                    steps: 1,
                    moments: EcoVec::new(),
                    start_hidden: EcoVec::new(),
                    controls: EcoVec::new(),
                    transition: None,
                    // The heading is the slide, so it gives what a
                    // `#slide` element gives.
                    master: slide_master(self.styled, node),
                    background: slide_background(self.styled, node),
                    scope: slide_scope(self.styled, node),
                    align_content: AlignContent::Start,
                    areas: None,
                });
                self.asks.push(Vec::new());
                // Its title is the heading, whatever the heading's
                // `slide-role`, which makes it no picture or speaker note.
                self.shown.push(true);
                self.slide_of.insert(key, index);
                // What follows it up to the next slide is its section's
                // handout notes, as it would be without the layout.
                self.holds_headers.extend(self.above.iter().cloned());
            }
        } else if builtin && name.name.as_str() == "section" {
            let first = self.slides.len();
            self.above.push(key.clone());
            for child in &node.children {
                self.visit(child);
            }
            self.above.pop();
            // A section that holds only section-header slides holds them
            // as one that holds a `#slide` does.
            if self.slides.len() > first {
                self.slide_of.insert(key, first);
            }
        } else {
            match self.owner {
                Owner::Deck => self.deck_notes.push(node.location),
                Owner::Section(i) => self.sections[i].handout_notes.push(node.location),
                Owner::Slide(i) => self.slides[i].handout_notes.push(node.location),
            }
        }
    }

    /// Records the blocks of a slide that an area may hold (D-1640-1): the
    /// elements `node` holds, `top` where they are blocks at the top of the
    /// slide, with a section's blocks in its place; and those a step
    /// control at the top holds that ask for an area of their own or are
    /// pictures.
    fn ask(&mut self, node: &StyledNode, top: bool, out: &mut Vec<Ask>) {
        for child in &node.children {
            let NodeName::Element(name) = &child.name else {
                self.nested(child);
                continue;
            };
            if off_pages(self.styled, child) {
                continue;
            }
            let mut role = role(self.styled, child);
            let builtin = name.namespace.is_none();
            let paragraph = builtin && name.name.as_str() == "paragraph";
            // A picture alone in its paragraph, as an image is.
            if paragraph && role.is_none() && self.is_picture(child) {
                role = Some(SlideRole::Picture);
            }
            let control = is_control(name);
            let area = slide_area(self.styled, child);
            let asked = area.is_some();
            // A section gives its place to its blocks unless it is set as
            // one: in an area of its own, or in a box or a layout
            // container, but for the section the slide's title opens.
            if builtin
                && name.name.as_str() == "section"
                && !asked
                && (self.plain(child) || self.opens_title(child))
            {
                self.ask(child, top, out);
                continue;
            }
            // The picture's area takes a picture that a step brings in too
            // (D-2227-1).
            if top || asked || role == Some(SlideRole::Picture) {
                out.push(Ask {
                    location: child.location,
                    span: child.span,
                    area,
                    role: role.filter(|&role| top || role == SlideRole::Picture),
                    top,
                    holds: match control {
                        true => self.leaves(child).unwrap_or_default(),
                        false => Vec::new(),
                    },
                    image: role == Some(SlideRole::Picture) && holds_image(child),
                });
            }
            if control && !asked {
                self.ask(child, false, out);
            } else if paragraph && !asked && role.is_none() {
                self.floating(child, out);
            } else {
                self.nested(child);
            }
        }
    }

    /// Whether paragraph `node` holds pictures and nothing else.
    fn is_picture(&self, node: &StyledNode) -> bool {
        let picture = |child: &StyledNode| {
            matches!(child.name, NodeName::Element(_))
                && !self.floats.contains(&child.location)
                && role(self.styled, child) == Some(SlideRole::Picture)
        };
        if node.children.is_empty() || !node.children.iter().all(picture) {
            return false;
        }
        let element = self.elements.get(&node.location);
        match element.and_then(|e| e.field(folio_component::BODY)) {
            Some(crate::eval::Value::Content(body)) => body.nodes().iter().all(|node| {
                matches!(
                    node,
                    crate::eval::Node::Element(_)
                        | crate::eval::Node::Space(_)
                        | crate::eval::Node::Parbreak(_)
                        | crate::eval::Node::Rule(_)
                )
            }),
            _ => false,
        }
    }

    /// Records the figures written in the text of paragraph `node` that are
    /// pictures, which leave it for the picture's area (D-2227-1), and the
    /// elements in it that ask for an area.
    fn floating(&mut self, node: &StyledNode, out: &mut Vec<Ask>) {
        for child in &node.children {
            if self.floats.contains(&child.location)
                && matches!(child.name, NodeName::Element(_))
                && slide_area(self.styled, child).is_none()
                && role(self.styled, child) == Some(SlideRole::Picture)
            {
                out.push(Ask {
                    location: child.location,
                    span: child.span,
                    area: None,
                    role: Some(SlideRole::Picture),
                    top: false,
                    holds: Vec::new(),
                    image: holds_image(child),
                });
            }
        }
        self.nested(node);
    }

    /// The blocks that step control `node` holds, those of a control in it
    /// among them, where each asks for an area or is a picture: its
    /// `slide-area`, and whether it is a picture.
    fn leaves(&self, node: &StyledNode) -> Option<Vec<(Option<EcoString>, bool)>> {
        let mut out = Vec::new();
        for child in &node.children {
            let NodeName::Element(name) = &child.name else {
                return None;
            };
            let area = slide_area(self.styled, child);
            let picture =
                role(self.styled, child) == Some(SlideRole::Picture) || self.is_picture(child);
            if area.is_some() || picture {
                out.push((area, picture));
            } else if is_control(name) {
                out.extend(self.leaves(child)?);
            } else {
                return None;
            }
        }
        Some(out)
    }

    /// Whether section `node` is set as its blocks would be without it.
    fn plain(&self, node: &StyledNode) -> bool {
        let props = &self.styled.properties;
        node.template.is_none()
            && crate::layout::draws_no_box(&node.style, props, node.span)
            && !self.containers.opened_by(&node.style, props)
    }

    /// Whether section `node` holds its slide's title itself.
    fn opens_title(&self, node: &StyledNode) -> bool {
        let title = self.slides.last().and_then(|slide| slide.title);
        title.is_some_and(|title| {
            node.children
                .iter()
                .any(|child| matches!(child.name, NodeName::Element(_)) && child.location == title)
        })
    }

    /// Records the elements in `node` that ask for an area though they are
    /// not at the top of their slide.
    fn nested(&mut self, node: &StyledNode) {
        for child in &node.children {
            if matches!(child.name, NodeName::Element(_)) {
                if off_pages(self.styled, child) {
                    continue;
                }
                if slide_area(self.styled, child).is_some() {
                    self.nested.push(child.span);
                }
            }
            self.nested(child);
        }
    }

    /// Records the slide roles and layouts of `node` and what it holds on
    /// slide `index`.
    fn roles(&mut self, node: &StyledNode, index: usize) {
        let NodeName::Element(_) = node.name else {
            for child in &node.children {
                self.roles(child, index);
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
        for child in &node.children {
            self.roles(child, index);
        }
    }
}

/// Whether an element is a step control that holds content (SPEC §10.1).
fn is_control(name: &folio_component::QualifiedName) -> bool {
    name.namespace.is_none() && matches!(name.name.as_str(), "only" | "uncover" | "alert")
}

/// Whether `node` is an image or holds one.
fn holds_image(node: &StyledNode) -> bool {
    matches!(&node.name, NodeName::Element(name)
        if name.namespace.is_none() && name.name.as_str() == "image")
        || node.children.iter().any(holds_image)
}

/// The blocks at the top of a slide `node`: the elements it holds, and in
/// place of a section, such as one that a heading on the slide opens, its
/// own, so that a slide written as a heading and its blocks splits between
/// them (SPEC §11.3). Speaker notes, which its pages leave out, are none.
fn top_blocks(styled: &Styled, node: &StyledNode) -> EcoVec<Location> {
    let mut out = EcoVec::new();
    for child in &node.children {
        match &child.name {
            NodeName::Element(_) if off_pages(styled, child) => {}
            NodeName::Element(name)
                if name.namespace.is_none() && name.name.as_str() == "section" =>
            {
                out.extend(top_blocks(styled, child));
            }
            NodeName::Element(_) => out.push(child.location),
            _ => {}
        }
    }
    out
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

/// Whether a node is an element that none of its slide's pages show:
/// speaker notes, and a `#blackout`.
fn off_pages(styled: &Styled, node: &StyledNode) -> bool {
    matches!(&node.name, NodeName::Element(name) if crate::model::is_blackout(name)
        || role(styled, node) == Some(SlideRole::Notes))
}

/// The slide role of a node, if it has one. A `#speaker` element's is
/// always `notes`, whatever the stylesheets say (D-1014-4).
fn role(styled: &Styled, node: &StyledNode) -> Option<SlideRole> {
    if let NodeName::Element(name) = &node.name
        && crate::model::is_speaker(name)
    {
        return Some(SlideRole::Notes);
    }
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

/// The area of its slide's layout a node names by its computed
/// `slide-area` (SPEC §11.3, D-1640-1), if it names one.
fn slide_area(styled: &Styled, node: &StyledNode) -> Option<EcoString> {
    match styled.value(node, "slide-area")? {
        folio_component::Value::Keyword(name) => Some(name.as_str().into()),
        folio_component::Value::Str(name) => Some(name.clone()),
        _ => None,
    }
}

/// Where the blocks of a slide stand (SPEC §11.3, D-1640-1, D-1640-2,
/// D-2227-1): `None` where its content flows in the box around the layout's
/// areas, as it does on a layout of the areas `title` and `body` alone
/// while no block names an area. Otherwise each block stands in the area it
/// names, the title in `title`, a picture in `picture` and the rest in
/// `body`. Without a `body` area, the rest flows in the box around the
/// areas, and the title with it; on a layout of `title` and `picture`
/// alone, the picture flows with them, which would else lie over them.
/// In a PowerPoint build, whose writer places images itself, a `picture`
/// area counts for the slides with a picture of another kind. The blocks
/// stand in areas too on a layout whose `align-areas` makes a row
/// (D-2059-1).
/// `align` is the slide's `align-content`. A name the layout has no area
/// of is warned of, once a layout, in `warned`.
#[allow(clippy::too_many_arguments)]
fn slide_areas(
    db: &dyn Db,
    build: Build<'_>,
    layout: Option<&SlideLayout>,
    size: Size,
    asks: &[Ask],
    title: Option<Location>,
    align: AlignContent,
    warned: &mut HashSet<(EcoString, EcoString)>,
) -> Option<SlideAreas> {
    let found = |name: &str| {
        let layout = layout?;
        let i = layout.areas.iter().rposition(|a| a.name.as_str() == name)?;
        Some((layout, i))
    };
    for ask in asks {
        let Some(name) = &ask.area else { continue };
        let of = layout.map(|l| l.name.clone()).unwrap_or_default();
        if found(name).is_some() || !warned.insert((of.clone(), name.clone())) {
            continue;
        }
        let diagnostic = match layout {
            Some(layout) => {
                let names: Vec<_> = layout
                    .areas
                    .iter()
                    .map(|area| format!("`{}`", area.name))
                    .collect();
                Diagnostic::warning(
                    ask.span,
                    eco_format!("the slide layout `{of}` has no area `{name}`"),
                )
                .with_hint(if names.is_empty() {
                    "it has no areas; the element stands where it would without `slide-area`".into()
                } else {
                    eco_format!(
                        "its areas are {}; the element stands where it would without \
                         `slide-area`",
                        names.join(", ")
                    )
                })
            }
            None => Diagnostic::warning(
                ask.span,
                eco_format!("no slide layout is defined, so there is no area `{name}`"),
            )
            .with_hint(eco_format!(
                "a stylesheet defines a layout as `slide-layout \"Name\" {{ title: \
                 area(..); {name}: area(..); }}`"
            )),
        };
        diag::report(db, diagnostic);
    }
    let layout = layout?;
    let asked = asks
        .iter()
        .any(|ask| ask.area.as_ref().is_some_and(|name| found(name).is_some()));
    let body = found("body").map(|(_, i)| i);
    let is_title = |ask: &Ask| ask.role == Some(SlideRole::Title) && title == Some(ask.location);
    // Whether a block stands in the area it names, or as a picture does.
    let stands = |name: Option<&EcoString>, picture: bool| {
        name.is_some_and(|name| found(name).is_some()) || picture && found("picture").is_some()
    };
    // Whether a block has no area to stand in.
    let rest = body.is_none()
        && asks.iter().any(|ask| {
            ask.top
                && (ask.holds.is_empty()
                    || ask
                        .holds
                        .iter()
                        .any(|(name, picture)| !stands(name.as_ref(), *picture)))
                && !is_title(ask)
                && !stands(ask.area.as_ref(), ask.role == Some(SlideRole::Picture))
        });
    // The PowerPoint writer puts images in the layout's picture placeholder
    // itself, with their captions (D-1734-1), and any other picture where
    // layout sets it.
    let placed = build.target(db) == folio_component::Target::Pptx
        && !asks
            .iter()
            .any(|ask| ask.role == Some(SlideRole::Picture) && !ask.image);
    let flows = |area: &Area| area.flows() || area.name.as_str() == "picture" && (rest || placed);
    if !asked && !layout.has_rows() && layout.areas.iter().all(flows) {
        return None;
    }
    let blocks: Vec<(Location, usize)> = asks
        .iter()
        .filter_map(|ask| {
            let named = ask.area.as_ref().and_then(|name| found(name));
            let of_role = || match ask.role {
                _ if is_title(ask) && !rest => found("title"),
                Some(SlideRole::Picture) => found("picture"),
                _ => None,
            };
            let own = named.or_else(of_role).map(|(_, i)| i);
            let area = own.or(body.filter(|_| ask.top))?;
            Some((ask.location, area))
        })
        .collect();
    // The areas that hold something, in the layout's order.
    let mut used: Vec<usize> = blocks.iter().map(|&(_, area)| area).collect();
    used.sort_unstable();
    used.dedup();
    let origin = layout.content(size)?.origin;
    let areas = used
        .iter()
        .map(|&i| {
            let area = &layout.areas[i];
            let row = layout.row(area);
            let align = row.and(layout.align_areas).unwrap_or(align);
            PlacedArea {
                name: area.name.clone(),
                rect: Rect::new(
                    Point::new(
                        size.width * area.x.get() - origin.x,
                        size.height * area.y.get() - origin.y,
                    ),
                    Size::new(
                        size.width * area.width.get(),
                        size.height * area.height.get(),
                    ),
                ),
                // A slide's title keeps its place, as it does above the
                // content that `align-content` moves.
                align: area.align.unwrap_or(if area.name.as_str() == "title" {
                    AlignContent::Start
                } else {
                    align
                }),
                row,
            }
        })
        .collect();
    Some(SlideAreas {
        areas,
        blocks: blocks
            .into_iter()
            .filter_map(|(block, area)| Some((block, used.binary_search(&area).ok()?)))
            .collect(),
    })
}

/// What [`rewrite`] reads of a build's slides.
struct Rewriting<'a> {
    styled: &'a Styled,
    /// The nodes that hold slides.
    holds: &'a HashSet<Key>,
    /// The slide each node is, or holds the first of.
    slide_of: &'a HashMap<Key, usize>,
    /// The page master of each slide.
    masters: &'a [EcoString],
    /// The floats on the slides.
    floats: &'a HashSet<Location>,
    /// Where the content of each slide stands ([`Slide::align_content`]).
    aligned: &'a HashMap<Location, AlignContent>,
    /// The first node of each slide, which marks its pages (D-1638-1).
    starts: &'a HashSet<Location>,
}

/// The `min-height` with which the node of a name and style keeps the height
/// its `reserve` gives it, where it is a live region that has one (SPEC
/// §10.6).
pub(super) fn reserved(
    name: &NodeName,
    style: &crate::style::ComputedStyle,
    props: &crate::style::Properties,
) -> Option<Abs> {
    match name {
        NodeName::Element(name) if name.namespace.is_none() && name.name.as_str() == "live" => {
            crate::live::reserved_content(style, props)
        }
        _ => None,
    }
}

/// `node` with each slide, and each node that holds one, on the master of
/// its slide, each slide's content aligned as its slide records, each live
/// region as tall as its `reserve` at least, and without the speaker notes,
/// which the pages of slides leave out, nor what stands outside the slides:
/// the children of a node that holds slides are only its slides and the
/// nodes that hold them.
fn rewrite(node: &StyledNode, on: &Rewriting<'_>, restyler: &mut Restyler<'_>) -> StyledNode {
    let key = (node.location, node.name.clone());
    let mut style = match on.slide_of.get(&key) {
        Some(&slide) => restyler.on_master(&node.style, &on.masters[slide]),
        None => node.style.clone(),
    };
    // A float stays on its slide: it is set where it is written.
    // So does a block a stylesheet places as one.
    let placed = match on.styled.value(node, "placement") {
        Some(folio_component::Value::Keyword(k)) => match k.as_str() {
            "margin" => Some(false),
            "here" => None,
            _ => Some(true),
        },
        _ => None,
    };
    if matches!(node.name, NodeName::Element(_))
        && placed.unwrap_or_else(|| on.floats.contains(&node.location))
    {
        style = restyler.here(&style);
    }
    // Each slide marks its pages, so that they know it (D-1638-1): a
    // section-header slide's heading and a slide a component declares too.
    if matches!(node.name, NodeName::Element(_)) && on.starts.contains(&node.location) {
        style = restyler.marked(&style);
    }
    // A slide's `align-content: auto` is what `doc` says, resolved here.
    if matches!(node.name, NodeName::Element(_))
        && let Some(&align) = on.aligned.get(&node.location)
        && align != AlignContent::of(&style, &on.styled.properties).unwrap_or_default()
    {
        style = restyler.align_content(&style, align.name());
    }
    // A live region keeps the height its `reserve` gives it (SPEC §10.6).
    if let Some(height) = reserved(&node.name, &style, &on.styled.properties) {
        style = restyler.at_least(&style, height);
    }
    let holder = on.holds.contains(&key);
    let children = node
        .children
        .iter()
        .filter(|child| {
            if holder {
                on.slide_of
                    .contains_key(&(child.location, child.name.clone()))
            } else {
                !off_pages(on.styled, child)
            }
        })
        .map(|child| rewrite(child, on, restyler))
        .collect();
    StyledNode {
        style,
        children,
        ..node.clone()
    }
}
