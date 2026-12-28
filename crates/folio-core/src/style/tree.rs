//! Styling the document tree (SPEC §2.1, §5.1): matching every node and
//! computing its style.
//!
//! Matching a node is a query keyed by what its rules can see of it: its
//! view, and the views of its ancestors ([`NodeView`]). The views hold a
//! node's position and previous siblings only when a rule of the build
//! tests them, as `+`, `:first`, `:last`, `:nth` and `:has` rules do. An
//! insertion therefore re-matches the inserted node and only the siblings
//! whose views it changes; every other node finds its match memoised, even
//! though the document tree it belongs to is new (SPEC §5.1).

use super::builtin_id;
use std::collections::{BTreeSet, HashMap, HashSet};
use std::sync::Arc;

use ecow::{EcoString, EcoVec, eco_format};
use folio_component::{BODY, LAYOUT_HINTS, Location, Name, QualifiedName, Target};
use folio_syntax::ast::{self, AstNode};
use folio_syntax::{FileId, Span, SyntaxNode};
use folio_text::Lang;

use super::computed::{Computed, ComputedStyle, Styler, Used};
use super::explain::Recorded;
use super::grid::{headers, parse_tracks, place};
use super::overrides::{OVERRIDE_LITERAL, is_style_field, is_styled, literal_colours};
use super::props::Properties;
use super::rules::{
    Cascade, Compiler, Decl, DeclValue, Once, Origin, Rule, StateRule, StepRule, TemplateKey,
    UseKey, cascade, has_token, template_key, use_key,
};
use super::selector::{Attr, CellPlace, Needs, NodeName, NodeView, Position, Role, Subject};
use super::template::{self, Expands, Expansion, Restyle, Template};
use super::value::{Declared, TokenScope, Values, check_property};
use crate::db::{Build, Db, SourceFile};
use crate::diag::{self, Diagnostic};
use crate::eval::{Content, Element, Node, Value};
use crate::locate::StyledChildren;
use crate::model::document;
use crate::pipeline::slides::{DEFAULT_INSET, DEFAULT_SLIDE_SIZE, SlideSheet, master_name};
use crate::project::ProjectPath;
use crate::text::{CellSpec, MAX_TRACKS};
use crate::variants::condition;
use crate::variants::select::{SpaceKind, is_block, measures};

mod frames;
mod generate;

/// The styled document of a build: a computed style for every node of its
/// document tree, and for the page.
#[derive(Debug, Clone, Eq, PartialEq, Hash)]
pub struct Styled {
    /// The properties the styles hold values for.
    pub properties: Arc<Properties>,
    /// The style of the default page master: `page { .. }`.
    pub page: ComputedStyle,
    /// The styles of the page masters (SPEC §7.1): for the default master,
    /// `blank` and each master a `page.name` rule names, a style for the
    /// first page or another, on each side, with its header's and
    /// footer's. [`Styled::master`] finds one.
    pub masters: EcoVec<MasterStyle>,
    /// The `doc` element.
    pub root: StyledNode,
    /// The `:step` rules of scoped rules in content, which apply in the
    /// variant and target, collected for step styling like those of the
    /// cascade ([`Cascade::step_rules`]).
    pub step_rules: EcoVec<StepRule>,
    /// The rules on component states of scoped rules in content, which
    /// apply in the variant and target, collected for state styling like
    /// those of the cascade ([`Cascade::state_rules`]).
    pub state_rules: EcoVec<StateRule>,
    /// The elements at whose `width` a declaration in a stylesheet or a
    /// scoped rule warned that it has no effect, which the text stage does
    /// not warn of again (SPEC §5.2).
    pub width_reported: BTreeSet<QualifiedName>,
    /// What the stylesheets say of slides (SPEC §11.3), which the Sequence
    /// stage reads ([`crate::pipeline::slides`]).
    pub slides: Arc<SlideSheet>,
    /// The `doc` element of the document tree with what graphic generators
    /// draw joined to their instances (SPEC §3.2), which the styles are of
    /// and Select reads; `None` where nothing is drawn, so the document
    /// tree is the model's.
    pub document: Option<Arc<Element>>,
    /// The states of animations sampled for `animation-frames` (SPEC
    /// §10.3) other than the final state, which the tree holds: what the
    /// text stage measures an animation's box from.
    pub frames: EcoVec<AnimationStates>,
}

/// How a graphic generator drew an instance in the Style stage (SPEC
/// §3.2): the file its functions are called from and what the Style stage
/// gave it beside the instance.
#[derive(Debug, Clone, Eq, PartialEq, Hash)]
pub struct GeneratedDrawing {
    /// The instance.
    pub location: Location,
    pub(crate) file: ProjectPath,
    pub(crate) inputs: crate::eval::DrawInputs,
}

/// The sampled states of an animation (SPEC §10.3) other than its final
/// one, which its place in the tree holds.
#[derive(Debug, Clone, Eq, PartialEq, Hash)]
pub struct AnimationStates {
    /// The animation's instance.
    pub location: Location,
    /// Its states before its final one, in the order of their times, the
    /// state at `from` first: each the animation with the state as its
    /// body, and its node, styled where the final state stands.
    pub states: EcoVec<(Element, StyledNode)>,
}

impl Styled {
    /// The sampled states of the animation at `location` before its final
    /// one, if it has frames (SPEC §10.3).
    pub fn animation_states(&self, location: Location) -> Option<&AnimationStates> {
        self.frames
            .iter()
            .find(|states| states.location == location)
    }
}

/// The style of a page master where it stands (SPEC §7.1): the style of
/// `page` and of its `header` and `footer`, as the rules that match a page
/// of that master's name, first or not, on that side, give them. The
/// header and footer inherit from the `doc` element.
#[derive(Debug, Clone, Eq, PartialEq, Hash)]
pub struct MasterStyle {
    /// The master's name: `None` for the default master.
    pub name: Option<EcoString>,
    /// Whether it styles the first page.
    pub first: bool,
    /// Whether it styles a left-hand page.
    pub left: bool,
    /// The page's style.
    pub page: ComputedStyle,
    /// The style of its header.
    pub header: ComputedStyle,
    /// The style of its footer.
    pub footer: ComputedStyle,
    /// What its pages draw behind all they show, after the background:
    /// graphic primitives on the page (SPEC §7.1, D-1637-1), with their
    /// styles, as the page's `backdrop` gives them.
    pub backdrop: Option<Arc<super::PageBackdrop>>,
    /// The colour its pages are filled with, behind all they show: a
    /// slide's background (SPEC §11.3), on the masters of slides alone.
    pub background: Option<folio_component::Color>,
    /// The top and the foot of the `body` area of the slides' layout, from
    /// the top of the page's body (SPEC §11.3, D-1634-1), on the masters of
    /// slides whose layout has one: `align-content` places a slide's
    /// content between them.
    pub body_area: Option<(folio_component::Abs, folio_component::Abs)>,
    /// The items and pieces of its header and footer (D-1331-1).
    pub parts: FurnitureParts,
    /// The slide master whose slides' pages it styles, by its index, where
    /// its footer is a slide master's (SPEC §11.3, D-2227-2), which stands
    /// at one place on every slide and not in the page's bottom margin.
    pub(crate) slide_footer: Option<usize>,
}

/// The styles of the items of a master's header and footer, set at the
/// start, the centre and the end of its line, and of the pieces
/// `piece(..)` prints in them (SPEC §7.8, D-1331-1).
#[derive(Debug, Clone, Default, PartialEq, Eq, Hash)]
pub struct FurnitureParts {
    /// The header's items: `start`, `center` and `end`.
    pub header: EcoVec<ComputedStyle>,
    /// The footer's items.
    pub footer: EcoVec<ComputedStyle>,
    /// The pieces the header, the footer and their items print, by the
    /// classes `piece(..)` gives them.
    pub pieces: EcoVec<PieceStyle>,
    /// The drawings of the graphic primitives they hold (D-2058-1).
    pub drawings: EcoVec<FurnitureDrawing>,
}

/// The drawings of graphic primitives written one after another in one
/// place of a master's furniture (D-2058-1).
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct FurnitureDrawing {
    /// Whether they are in the footer, else in the header.
    pub footer: bool,
    /// The item they are in (0 for `start`, 1 `center`, 2 `end`), if any.
    pub item: Option<usize>,
    /// The place of the first of the primitives among those of the
    /// place's `content`, as its value counts them.
    pub first: usize,
    /// The drawings, styled: one for the primitives next to each other
    /// with one unit.
    pub drawings: EcoVec<super::TemplateDrawing>,
}

/// The style of the pieces of one class list in one place of a master's
/// furniture (D-1331-1).
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct PieceStyle {
    /// Whether it is in the footer, else in the header.
    pub footer: bool,
    /// The item it is in (0 for `start`, 1 `center`, 2 `end`), if any.
    pub item: Option<usize>,
    /// Its classes, in order and each once, separated by spaces
    /// (`style::tree::class_set`).
    pub classes: EcoString,
    /// Its style.
    pub style: ComputedStyle,
}

impl FurnitureParts {
    /// The drawings that start at the `n`th graphic primitive of the
    /// `content` of the header or footer, or of one of its items: none
    /// for one drawn with those before it, or that shows nothing.
    pub fn drawings(
        &self,
        footer: bool,
        item: Option<usize>,
        n: usize,
    ) -> &[super::TemplateDrawing] {
        self.drawings
            .iter()
            .find(|d| d.footer == footer && d.item == item && d.first == n)
            .map_or(&[], |d| d.drawings.as_slice())
    }

    /// The style of a piece of `classes` in the header or footer, or one
    /// of its items; `None` where none was computed.
    pub fn piece(
        &self,
        footer: bool,
        item: Option<usize>,
        classes: &str,
    ) -> Option<&ComputedStyle> {
        let classes = class_set(classes);
        let here = || {
            self.pieces
                .iter()
                .filter(move |p| p.footer == footer && p.item == item)
        };
        if let Some(piece) = here().find(|p| p.classes == classes) {
            return Some(&piece.style);
        }
        // A piece of classes no style was computed for, as a package's
        // function may print: that of the most of its classes there is.
        let wanted: Vec<&str> = classes.split(' ').collect();
        let count = |p: &&PieceStyle| match p.classes.is_empty() {
            true => 0,
            false => p.classes.split(' ').count(),
        };
        here()
            .filter(|p| p.classes.is_empty() || p.classes.split(' ').all(|c| wanted.contains(&c)))
            .max_by_key(count)
            .map(|p| &p.style)
    }
}

/// `classes`, separated by spaces, in order and each once: the key a
/// piece's style is kept under, whatever order a piece names them in.
pub(crate) fn class_set(classes: &str) -> EcoString {
    let mut set: Vec<&str> = classes.split_whitespace().collect();
    set.sort_unstable();
    set.dedup();
    EcoString::from(set.join(" "))
}

/// The most classes a stylesheet's piece rules may name for every
/// combination of them to be styled for a component's furniture.
const PIECE_CLASS_SETS: usize = 6;

impl Styled {
    /// The style of master `name` (`None` for the default master) on the
    /// first page or another, on the left or the right: that of the
    /// default master where no rule names it.
    pub fn master(&self, name: Option<&str>, first: bool, left: bool) -> &MasterStyle {
        let find = |name: Option<&str>| {
            self.masters
                .iter()
                .find(|m| m.name.as_deref() == name && m.first == first && m.left == left)
        };
        find(name)
            .or_else(|| find(None))
            .expect("every styled tree has the default master's styles")
    }
}

/// The view of a page of master `name` (`None` for the default master),
/// first or not, on the left or the right (SPEC §7.1).
pub(crate) fn master_view(name: Option<&EcoString>, first: bool, left: bool) -> NodeView {
    let mut view = super::rules::page_view();
    view.subject.classes = name.into_iter().cloned().collect();
    view.pos = Position {
        first,
        left,
        right: !left,
        ..Position::default()
    };
    view
}

/// Whether a `content` value calls a component's furniture function: any
/// call but the core's own.
fn calls_component(value: Option<&folio_component::Value>) -> bool {
    use folio_component::Value;
    let items = match value {
        Some(Value::Array(items)) => items.as_slice(),
        Some(single) => std::slice::from_ref(single),
        None => &[],
    };
    items.iter().any(|item| {
        matches!(item, Value::Call(name, _)
            if !folio_component::is_reserved_furniture(name.as_str()))
    })
}

/// The classes of the pieces a `content` value prints (D-1331-1).
fn piece_classes(value: Option<&folio_component::Value>) -> Vec<EcoString> {
    use folio_component::Value;
    let items = match value {
        Some(Value::Array(items)) => items.as_slice(),
        Some(single) => std::slice::from_ref(single),
        None => &[],
    };
    items
        .iter()
        .filter_map(|item| match item {
            Value::Call(name, args) if name.as_str() == "piece" => match args.get(1) {
                Some(Value::Str(classes)) => Some(class_set(classes)),
                _ => Some(EcoString::new()),
            },
            _ => None,
        })
        .collect()
}

/// A node of the document tree with its computed style.
///
/// The tree has the shape of the document tree: an element's children are
/// the elements of its body and a part for each slot and content field
/// other than the body, in the canonical order of its fields (SPEC §4.3),
/// which does not depend on how a call was written. A part holds the
/// elements of its content.
///
/// A node names the element it styles by its location, so later stages
/// that drop or add nodes keep every node with its element
/// ([`crate::locate::StyledChildren`]).
///
/// A `math` element whose formula holds a vector has one more child, the
/// part [`VECTOR_PART`]: the style its vectors take, matched as the `math`
/// element with the class `vector` and inheriting from it, so that
/// `math.vector { math-style: arrow; }` styles them (SPEC §8.1). Math
/// layout finds it with [`StyledNode::vector_style`].
///
/// A `footnote` element has one more child too, the part [`NOTE_PART`]:
/// the style of its note, matched as the footnote and inheriting from the
/// `doc` element rather than from the anchor, as the footnote's body does
/// (SPEC §7.8). Only `lang` follows the anchor, and `font` too where the
/// anchor's language, by language and script, is another than the
/// document's. The text stage finds it with [`StyledNode::note_style`].
#[derive(Debug, Clone, Eq, PartialEq, Hash)]
pub struct StyledNode {
    /// The element's name, or the part's.
    pub name: NodeName,
    /// The element, or the element whose part it is.
    pub span: Span,
    /// The location of the element, or of the element whose part it is.
    pub location: Location,
    /// Its style.
    pub style: ComputedStyle,
    /// Its children.
    pub children: EcoVec<StyledNode>,
    /// The render template the element is shown with (SPEC §5.3),
    /// expanded: what the text stage collects in place of its content.
    /// `None` for an element without one, and for a part.
    pub template: Option<Arc<Expansion>>,
    /// The element's block trailer (SPEC §5.1, §5.2), expanded: the pieces
    /// its computed `trailer` gives, which the text stage sets at the end
    /// of the last line of the element's first paragraphs. `None` for an
    /// element without one, and for a part.
    pub trailer: Option<Arc<Expansion>>,
}

/// The name of the part of a `math` element that holds the style of its
/// vectors (see [`StyledNode`]).
pub const VECTOR_PART: &str = "vector";

/// The name of the part of an `axis` element that holds the style of its
/// ticks (SPEC §9.1): matched as a part of the axis and inheriting from it,
/// so that `axis > tick { stroke-color: .. }` or `plot tick { .. }` styles
/// them. The text stage finds it with [`StyledNode::part`].
pub const TICK_PART: &str = "tick";

/// The name of the part of an `axis` element that holds the style of its
/// minor ticks, as [`TICK_PART`] does its ticks; the base stylesheet hides
/// them (`display: none`).
pub const MINOR_TICK_PART: &str = "minor-tick";

/// The name of the part of an `image` element whose file does not exist
/// that holds the style of the box standing for it (SPEC §7.2, #1341),
/// matched and found as [`TICK_PART`] is.
pub const PLACEHOLDER_PART: &str = "placeholder";

/// The name of the part of a `footnote` element that holds the style of
/// its note (see [`StyledNode`]).
pub const NOTE_PART: &str = "note";

/// The name of the part that holds the style of an element's marker (SPEC
/// §4.5, D-2050-1), matched as a part of the element and inheriting from
/// it; for a figure, whose marker starts its caption, a part of the
/// caption. Only a build with a rule for markers has it
/// ([`StyledNode::marker_style`]).
pub const MARKER_PART: &str = "marker";

impl StyledNode {
    /// The style of the vectors of a `math` element's formula: its part
    /// [`VECTOR_PART`], present when the formula holds a vector. `None` for
    /// any other node.
    pub fn vector_style(&self) -> Option<&StyledNode> {
        self.children.iter().find(
            |child| matches!(&child.name, NodeName::Part(name) if name.as_str() == VECTOR_PART),
        )
    }

    /// The child part `name` of a node, such as an axis's [`TICK_PART`].
    pub fn part(&self, name: &str) -> Option<&StyledNode> {
        self.children
            .iter()
            .find(|child| matches!(&child.name, NodeName::Part(n) if n.as_str() == name))
    }

    /// The style of the marker that starts this node, an element or a
    /// figure's caption: that of its part [`MARKER_PART`] where a rule
    /// styles markers, else its own (SPEC §4.5, D-2050-1).
    pub fn marker_style(&self) -> &ComputedStyle {
        // Last, after a content field of the same name.
        let marker = self.children.iter().rev().find(
            |child| matches!(&child.name, NodeName::Part(name) if name.as_str() == MARKER_PART),
        );
        marker.map_or(&self.style, |marker| &marker.style)
    }

    /// The style of a `footnote` element's note: its part [`NOTE_PART`].
    /// `None` for any other node.
    pub fn note_style(&self) -> Option<&StyledNode> {
        self.children
            .iter()
            .find(|child| matches!(&child.name, NodeName::Part(name) if name.as_str() == NOTE_PART))
    }
}

impl Styled {
    /// The computed value of a property of a node, by the property's name,
    /// for tests and debugging.
    pub fn value<'a>(
        &'a self,
        node: &'a StyledNode,
        property: &str,
    ) -> Option<&'a folio_component::Value> {
        let name = QualifiedName::new(property)?;
        let id = self.properties.find(&name)?;
        node.style.value(&self.properties, id)
    }

    /// Every node, depth first, parents before children.
    pub fn nodes(&self) -> Vec<&StyledNode> {
        fn walk<'a>(node: &'a StyledNode, out: &mut Vec<&'a StyledNode>) {
            out.push(node);
            for child in &node.children {
                walk(child, out);
            }
        }
        let mut out = Vec::new();
        walk(&self.root, &mut out);
        out
    }
}

/// The view of an ancestor, interned with the views of its own ancestors.
#[salsa::interned(debug)]
struct ContextKey<'db> {
    #[returns(ref)]
    view: NodeView,
    #[returns(copy)]
    parent: Option<ContextKey<'db>>,
}

/// What matching sees of a node in a build.
#[salsa::interned(debug)]
struct MatchKey<'db> {
    #[returns(copy)]
    build: Build<'db>,
    #[returns(ref)]
    view: NodeView,
    #[returns(copy)]
    context: Option<ContextKey<'db>>,
}

/// The rules of the build's cascade that match a node, as indices into
/// its rules, lowest priority first.
#[salsa::tracked(returns(ref))]
fn match_node<'db>(db: &'db dyn Db, key: MatchKey<'db>) -> EcoVec<u32> {
    let cascade = cascade(db, key.build(db));
    let mut chain = vec![key.view(db)];
    let mut context = key.context(db);
    while let Some(ancestor) = context {
        chain.push(ancestor.view(db));
        context = ancestor.parent(db);
    }
    let subject = &chain[0].subject;
    cascade
        .candidates(&subject.name, &subject.classes, subject.label.as_ref())
        .into_iter()
        .filter(|&i| cascade.rules[i as usize].selector.matches(&chain))
        .collect()
}

/// Styles a build's document: matches every node against the build's
/// rules and computes its style. `None` when the document could not be
/// built.
#[salsa::tracked(returns(ref))]
pub fn styles(db: &dyn Db, build: Build<'_>) -> Option<Styled> {
    style_pass(db, build)
        .as_ref()
        .map(|(styled, _, _)| styled.clone())
}

/// How each instance a graphic generator drew in a build was drawn (SPEC
/// §3.2): what the drawing was keyed on beside the instance, so that the
/// live renderer can draw it again where an animation's state changes it
/// (§10.3, §13.3). A query of its own, as [`font_declarations`] is, so that
/// a change to what a generator was given that leaves its drawing as it
/// was does not reach the stages that read styles.
#[salsa::tracked(returns(ref))]
pub fn generated_drawings(db: &dyn Db, build: Build<'_>) -> EcoVec<GeneratedDrawing> {
    style_pass(db, build)
        .as_ref()
        .map(|(_, _, generated)| generated.clone())
        .unwrap_or_default()
}

/// The styles of a build's document with the `font` declarations that set
/// elements' fonts ([`font_declarations`]), recorded in the same walk.
/// [`styles`] and [`font_declarations`] each take their part, so that a
/// change to the spans of declarations alone does not reach the stages
/// that read styles.
#[salsa::tracked(returns(ref))]
#[allow(clippy::type_complexity)]
fn style_pass(
    db: &dyn Db,
    build: Build<'_>,
) -> Option<(Styled, EcoVec<(Location, Span)>, EcoVec<GeneratedDrawing>)> {
    // A layout pass is styled as the build is, and so is a step of a deck,
    // then step by step.
    let base = build.base(db);
    if base != build {
        return style_pass(db, base).clone();
    }
    // A sample page's build styles the document the defaults do, which
    // holds every rendering of its live regions (SPEC §10.6).
    if build.sample(db).is_some() {
        return style_pass(db, build.without_sample(db)).clone();
    }
    // A build that shows what its variant hides is styled as the build is:
    // Select keeps what it would leave out (SPEC §12.4, D-153-1).
    if build.ghosts(db) {
        return style_pass(db, build.without_ghosts(db)).clone();
    }
    let pre = pre_pass(db, build).as_ref()?;
    let (mut styled, fonts, generated) = generate::apply(db, build, pre);
    // The sampled states of animations with frames, beside the tree,
    // which keeps each one's final state (SPEC §10.3).
    styled.frames = frames::states(db, build, pre);
    Some((styled, fonts, generated))
}

/// The styles of a build's document without what graphic generators draw,
/// with the `font` declarations recorded: the first walk of
/// [`style_pass`], which generators read the computed values of their
/// instances and children from, in their own build and in those of the
/// other variants of its numbering group (SPEC §3.2).
#[salsa::tracked(returns(ref))]
pub fn pre_pass(db: &dyn Db, build: Build<'_>) -> Option<(Styled, EcoVec<(Location, Span)>)> {
    style_build(db, build, false, true).map(|(styled, _, fonts)| (styled, fonts))
}

/// Where each block of a grid starts, by its location, in the order the
/// blocks are placed, as the style stage places them for `:nth-col(n)`,
/// `:nth-row(n)` and `:header` (SPEC §5.1, §7.4): for `folio query`, whose
/// selectors may test places that no rule of the build's stylesheets
/// does (#644). The build is styled again with every grid's blocks placed,
/// so that builds whose rules test no places do not work them out. Empty
/// when the document could not be built.
#[salsa::tracked(returns(ref))]
pub fn cell_places(db: &dyn Db, build: Build<'_>) -> EcoVec<(Location, CellPlace)> {
    if styles(db, build).is_none() {
        return EcoVec::new();
    }
    style_build(db, build, true, false)
        .map(|(_, places, _)| places)
        .unwrap_or_default()
}

/// The `font` declarations that set an element's own computed `font`, with
/// the element's location, in document order: the declaration the cascade
/// chose among its rules, scoped rules and local overrides, where its value
/// fits (#788). An element without one inherits its parent's `font`. The
/// declarations of parts are not recorded: a part's text is credited to
/// its element. Step styling does not add to them yet: a `:step` rule's
/// `font` is not recorded. Empty when the document could not be built.
#[salsa::tracked(returns(ref))]
pub fn font_declarations(db: &dyn Db, build: Build<'_>) -> EcoVec<(Location, Span)> {
    style_pass(db, build)
        .as_ref()
        .map(|(_, fonts, _)| fonts.clone())
        .unwrap_or_default()
}

/// The span of the `font` declaration that set the computed `font` of the
/// element at `location` ([`font_declarations`]): its own, or that of the
/// nearest element around it with one. `None` where the font is the
/// initial one, the element is not in the build's styled tree, or it is
/// inside a footnote's note, whose font the path to it does not give.
pub fn font_declaration(db: &dyn Db, build: Build<'_>, location: Location) -> Option<Span> {
    fn path<'a>(node: &'a StyledNode, location: Location, out: &mut Vec<&'a StyledNode>) -> bool {
        out.push(node);
        if node.location == location || node.children.iter().any(|child| path(child, location, out))
        {
            return true;
        }
        out.pop();
        false
    }
    if location == Location::DETACHED {
        return None;
    }
    let styled = styles(db, build).as_ref()?;
    let mut chain = Vec::new();
    if !path(&styled.root, location, &mut chain) {
        return None;
    }
    // A footnote's note takes its font from the document, or from the
    // anchor in another language (SPEC §7.8), which the path does not
    // follow: text in a footnote, its marker included, is credited to no
    // declaration.
    let footnote = |node: &&StyledNode| {
        matches!(&node.name, NodeName::Element(name)
            if name.namespace.is_none() && name.name.as_str() == "footnote")
    };
    if chain.iter().any(footnote) {
        return None;
    }
    // The depth of each element on the path; the deepest declaration
    // wins.
    let depths: HashMap<Location, usize> = chain
        .iter()
        .enumerate()
        .map(|(depth, node)| (node.location, depth))
        .collect();
    font_declarations(db, build)
        .iter()
        .filter_map(|(at, span)| depths.get(at).map(|depth| (*depth, *span)))
        .max_by_key(|(depth, _)| *depth)
        .map(|(_, span)| span)
}

/// The elements of a styled tree that `targets` names, with all they hold,
/// and those that hold them: what declarations of the targets style again.
pub(crate) fn holding(root: &StyledNode, targets: &HashSet<Location>) -> HashSet<Location> {
    fn visit(
        node: &StyledNode,
        targets: &HashSet<Location>,
        path: &mut Vec<Location>,
        out: &mut HashSet<Location>,
    ) {
        let element = matches!(node.name, NodeName::Element(_));
        if element && targets.contains(&node.location) {
            out.extend(path.iter().copied());
            mark_all(node, out);
            return;
        }
        if element {
            path.push(node.location);
        }
        for child in &node.children {
            visit(child, targets, path, out);
        }
        if element {
            path.pop();
        }
    }
    /// Records every element `node` holds, and itself.
    fn mark_all(node: &StyledNode, out: &mut HashSet<Location>) {
        if matches!(node.name, NodeName::Element(_)) {
            out.insert(node.location);
        }
        for child in &node.children {
            mark_all(child, out);
        }
    }
    let mut out = HashSet::new();
    visit(root, targets, &mut Vec::new(), &mut out);
    out
}

/// What [`style_build`] gives: the styles, the places of grids' blocks
/// and the `font` declarations recorded.
type StyleBuild = (
    Styled,
    EcoVec<(Location, CellPlace)>,
    EcoVec<(Location, Span)>,
);

/// The `doc` element of a build styled with the declarations of a step's
/// `:step` rules added to the elements they match (SPEC §10.2): what each
/// element of the step, and all it holds, computes on that step. `steps`
/// gives each element's declarations, lowest priority first. `None` when
/// the document could not be styled.
///
/// Only the elements in `affected`, and what they hold, are styled again:
/// any other element keeps its node of `base`, the style stage's tree, as
/// no rule of the step reaches it.
pub(crate) fn styled_with_steps<'a>(
    db: &'a dyn Db,
    build: Build<'a>,
    steps: HashMap<Location, EcoVec<StepDecl>>,
    base: &'a StyledNode,
    affected: HashSet<Location>,
) -> Option<StyledNode> {
    let project = build.project(db);
    let cascade = cascade(db, build);
    let doc = document(
        db,
        project,
        build.variant(db).clone(),
        build.version(db).clone(),
    )
    .as_ref()?;
    // The document with what generators draw, which the styles are of.
    let root = match styles(db, build)
        .as_ref()
        .and_then(|s| s.document.as_deref())
    {
        Some(root) => root,
        None => &doc.root,
    };
    let tokens = cascade.tokens();
    let compiler = Compiler::for_cascade(db, project, cascade, &tokens);
    // What styling the build reports, it reports already; a build keeps
    // each diagnostic once.
    compiler.hold_once();
    let mut walker = Walker::new(db, build, cascade, &compiler, false, false);
    let mut found = Vec::new();
    collect_rules(root, &mut found);
    walker.has_scoped = !found.is_empty();
    for node in found {
        walker.compile_scoped(node);
    }
    walker.step_decls = Some(steps);
    let mut reuse = HashMap::new();
    collect_nodes(base, &mut reuse);
    walker.reuse = Some((reuse, affected));
    // A generated instance's children as written, as the style stage saw
    // them (SPEC §3.2).
    if !std::ptr::eq(root, &doc.root) {
        walker.originals = generate::originals(db, build, &doc.root);
        walker.drawn = generate::drawn(root, &walker.originals);
    }
    let root = walker.root(root);
    walker.styler.finish();
    drop(compiler.take_held());
    Some(root)
}

/// Styles a build's document ([`styles`]), placing the blocks of every
/// grid in columns when `columns`, as well as where a rule tests them,
/// with the columns of the blocks placed ([`cell_places`]).
/// When `fonts`, it records the `font` declarations that set elements'
/// fonts ([`font_declarations`]).
fn style_build(db: &dyn Db, build: Build<'_>, columns: bool, fonts: bool) -> Option<StyleBuild> {
    style_walk(db, build, columns, fonts, false).map(|(built, _)| built)
}

/// What the walk used to compute the style of each element of a build, by
/// location, the first instance of each (`explain::explain`): the build is
/// styled as [`style_pass`] styles it, its first walk with every section
/// walked in place, then again where graphic generators' drawings stand
/// ([`generate::apply`]), whose records replace the first walk's. Once per
/// revision, so that the inspector looks each element up. `None` when the
/// document could not be built.
#[salsa::tracked(returns(ref))]
pub(super) fn explain_walk(db: &dyn Db, build: Build<'_>) -> Option<Arc<RecordedStyles>> {
    let ((styled, _, fonts), mut recorded) = style_walk(db, build, false, true, true)?;
    generate::apply_into(db, build, &(styled, fonts), Some(&mut recorded));
    Some(Arc::new(recorded))
}

/// What [`explain_walk`] records, by element.
pub(super) type RecordedStyles = crate::hash::FastMap<Location, Recorded>;

/// [`style_build`], recording what the style of each element was computed
/// from when `explain`.
fn style_walk(
    db: &dyn Db,
    build: Build<'_>,
    columns: bool,
    fonts: bool,
    explain: bool,
) -> Option<(StyleBuild, RecordedStyles)> {
    let project = build.project(db);
    // The rules first, so that their errors are reported even when the
    // document cannot be built.
    let cascade = cascade(db, build);
    let doc = document(
        db,
        project,
        build.variant(db).clone(),
        build.version(db).clone(),
    )
    .as_ref()?;
    let tokens = cascade.tokens();
    let compiler = Compiler::for_cascade(db, project, cascade, &tokens);
    compiler.hold_once();
    let mut walker = Walker::new(db, build, cascade, &compiler, fonts, columns);

    // Scoped rules in content are rare: when there are none, matching them
    // costs nothing.
    let mut found = Vec::new();
    collect_rules(&doc.root, &mut found);
    walker.has_scoped = !found.is_empty();
    for node in found {
        walker.compile_scoped(node);
    }
    walker.blocks = !walker.has_scoped && !columns && fonts && !explain;
    walker.explain = explain;

    let root = walker.root(&doc.root);
    // Pages take `rem` lengths at the document's font size (D-1635-1).
    walker.styler.set_root(Some(root.style.root_size()));
    let page = {
        let key = MatchKey::new(db, build, super::rules::page_view(), None);
        // The rules of every page: `page:not(:first)` matches this view too.
        let matched: EcoVec<u32> = match_node(db, key)
            .iter()
            .copied()
            .filter(|&r| {
                let subject = cascade.rules[r as usize].selector.steps.last();
                subject.is_none_or(|(_, page)| !page.tells_pages_apart())
            })
            .collect();
        walker.compute(None, &matched, &EcoVec::new())
    };
    // The masters the rules name, `page:not(.landscape)` too, and `blank`,
    // which pads the document (SPEC §7.1).
    let mut names: BTreeSet<EcoString> = cascade
        .rules
        .iter()
        .filter_map(|rule| {
            let (_, page) = rule.selector.steps.first()?;
            (page.name == Some(NodeName::Page)).then(|| page.tested_classes().cloned())
        })
        .flatten()
        .collect();
    names.insert("blank".into());
    let two_sided = matches!(
        page.value(&cascade.properties, builtin_id!("sides")),
        Some(folio_component::Value::Keyword(k)) if k.as_str() == "two"
    );
    let mut masters = EcoVec::new();
    // The item rules warned of, once each, whatever master they style.
    let mut warned_items = HashSet::new();
    for name in std::iter::once(None).chain(names.iter().map(Some)) {
        for first in [false, true] {
            for left in [false, true] {
                let view = master_view(name, first, left);
                let key = MatchKey::new(db, build, view.clone(), None);
                let matched = match_node(db, key).clone();
                let style = walker.compute(None, &matched, &EcoVec::new());
                let (header, footer, backdrop, parts) = walker.master_furniture(
                    name,
                    first,
                    left,
                    &style,
                    &root.style,
                    two_sided,
                    Some(&mut warned_items),
                );
                // What a blank page prints in its body is in the document's
                // language, unless the page has one of its own (D-2127-1).
                let own = matched
                    .iter()
                    .flat_map(|&r| &cascade.rules[r as usize].declarations)
                    .any(|decl| decl.prop == builtin_id!("lang"));
                let lang = walker.language(if own { &style } else { &root.style });
                let style = walker.with_words(&style, Some(&lang), None);
                masters.push(MasterStyle {
                    name: name.cloned(),
                    first,
                    left,
                    page: style,
                    header,
                    footer,
                    backdrop,
                    background: None,
                    body_area: None,
                    parts,
                    slide_footer: None,
                });
            }
        }
    }
    super::rules::unread_doc_fields(db, project, &doc.root);
    walker.styler.finish();
    // What is given once per build: the first of each in the document.
    let mut once = HashSet::new();
    for (key, diagnostic) in compiler.take_held() {
        if once.insert(key) {
            diag::report(db, diagnostic);
        }
    }
    let styled = Styled {
        properties: cascade.properties.clone(),
        page,
        masters,
        root,
        step_rules: walker.step_rules,
        state_rules: walker.state_rules,
        width_reported: compiler.width_reported.take(),
        slides: cascade.slides.clone(),
        document: None,
        frames: EcoVec::new(),
    };
    let places = walker
        .placed_in_order
        .iter()
        .map(|location| (*location, walker.cell_places[location]))
        .collect();
    Some(((styled, places, walker.font_declarations), walker.explained))
}

impl<'a> Walker<'a> {
    /// The style of the footer of slide master `master` on its slides' pages
    /// (SPEC §11.3, D-2227-2), in the furniture's parent `root`: its own, or
    /// that of the deck's master, `deck`, where it has none, in the text
    /// style of its own `body`. Its items, the text at the centre and the
    /// slide's number at the end, take the place of the footer's in
    /// `parts`. `None` where neither master has a footer, or it is empty and
    /// the pages' own is not replaced.
    fn slide_footer(
        &mut self,
        master: Option<usize>,
        deck: Option<usize>,
        root: &ComputedStyle,
        parts: &mut FurnitureParts,
    ) -> Option<ComputedStyle> {
        let sheet = &self.cascade.slides;
        let own = &sheet.masters[master?];
        let footer = match &own.footer {
            Some(footer) => footer,
            None => sheet.masters[deck?].footer.as_ref()?,
        };
        // The deck's master styles the document (D-1314-1), and so `root`.
        let body = match master == deck {
            true => None,
            false => own.placeholder("body").map(|body| &body.declarations),
        };
        let text = match body {
            Some(body) => self.compute(Some(root), &EcoVec::new(), body),
            None => root.clone(),
        };
        let decl = |prop, value: Declared| Decl {
            prop,
            value: DeclValue::Value(value),
            span: Span::detached(),
        };
        let mut decls = EcoVec::from([decl(
            builtin_id!("font-size"),
            super::slide_footer::footer_size(),
        )]);
        decls.extend(footer.declarations.iter().cloned());
        let style = self.compute(Some(&text), &EcoVec::new(), &decls);
        // Both print all of the `content`, which each page divides between
        // them (`Furnisher::slide_footer`).
        let none = Declared::Value(Value::None);
        let shown = footer.content.as_ref().unwrap_or(&none);
        parts.footer = [(&none, "start"), (shown, "center"), (shown, "end")]
            .into_iter()
            .map(|(content, align)| {
                let align = Declared::Keyword(Name::new(align).expect("an identifier"));
                let decls = EcoVec::from([
                    decl(builtin_id!("content"), content.clone()),
                    decl(builtin_id!("align"), align),
                ]);
                self.compute(Some(&style), &EcoVec::new(), &decls)
            })
            .collect();
        parts.pieces.retain(|piece| !piece.footer);
        parts.drawings.retain(|drawing| !drawing.footer);
        Some(style)
    }

    /// The styles of the header, the footer, the backdrop and the furniture's
    /// items and pieces of master `name`'s pages, first or not, on the left
    /// or the right, whose page takes `page`, in the furniture's parent
    /// `root` (D-1331-1, D-1638-1). The warnings of items that take the
    /// place of their furniture's `content` go out once per span in
    /// `warned`, and not at all without it.
    #[allow(clippy::too_many_arguments)]
    fn master_furniture(
        &mut self,
        name: Option<&EcoString>,
        first: bool,
        left: bool,
        page: &ComputedStyle,
        root: &ComputedStyle,
        two_sided: bool,
        mut warned: Option<&mut HashSet<Span>>,
    ) -> (
        ComputedStyle,
        ComputedStyle,
        Option<Arc<super::PageBackdrop>>,
        FurnitureParts,
    ) {
        let db = self.db;
        let build = self.build;
        let cascade = self.cascade;
        let view = master_view(name, first, left);
        let context = Some(ContextKey::new(db, view, None));
        let part = |walker: &mut Self, part: &str| {
            let mut view = super::rules::page_view();
            view.subject.name = NodeName::Part(Name::new(part).expect("a name"));
            let key = MatchKey::new(db, build, view, context);
            // Only rules that name the page reach its header and
            // footer: a bare `header` rule styles the headers that
            // render templates make (SPEC §5.3, §7.1).
            let matched: EcoVec<u32> = match_node(db, key)
                .iter()
                .copied()
                .filter(|&r| super::rules::is_furniture(&cascade.rules[r as usize].selector.steps))
                .collect();
            walker.compute(Some(root), &matched, &EcoVec::new())
        };
        let header = part(self, "header");
        let footer = part(self, "footer");
        let backdrop = self.page_backdrop(page, context, root, first, left, two_sided);
        // The items and pieces of the header and footer
        // (D-1331-1): parts of the page's header or footer, as
        // `page header start` and `page footer piece.stamp`
        // name them.
        let mut parts = FurnitureParts::default();
        let content_id = super::builtin(&cascade.properties, "content");
        let page_context = ContextKey::new(db, master_view(name, first, left), None);
        for (in_footer, furniture_name, style) in
            [(false, "header", &header), (true, "footer", &footer)]
        {
            let mut furniture_view = super::rules::page_view();
            furniture_view.subject.name =
                NodeName::Part(Name::new(furniture_name).expect("a name"));
            let furniture_context = ContextKey::new(db, furniture_view, Some(page_context));
            let compute_part = |walker: &mut Self,
                                part: &str,
                                classes: EcoVec<EcoString>,
                                context: ContextKey<'_>,
                                parent: &ComputedStyle| {
                let mut view = super::rules::page_view();
                view.subject.name = NodeName::Part(Name::new(part).expect("a name"));
                view.subject.classes = classes;
                let key = MatchKey::new(db, build, view, Some(context));
                let matched: EcoVec<u32> = match_node(db, key)
                    .iter()
                    .copied()
                    .filter(|&r| {
                        super::rules::is_furniture(&cascade.rules[r as usize].selector.steps)
                    })
                    .collect();
                let span = matched.last().map(|&r| cascade.rules[r as usize].span);
                (walker.compute(Some(parent), &matched, &EcoVec::new()), span)
            };
            let mut items = EcoVec::new();
            let prints = |style: &ComputedStyle| {
                !matches!(
                    style.value(&cascade.properties, content_id),
                    None | Some(folio_component::Value::None)
                )
            };
            for item in super::rules::FURNITURE_ITEMS {
                let (item_style, span) =
                    compute_part(self, item, EcoVec::new(), furniture_context, style);
                // The items win over the part's own `content`
                // (D-1331-1), which is then not printed.
                if prints(&item_style)
                    && prints(style)
                    && let Some(span) = span
                    && let Some(warned) = warned.as_deref_mut()
                    && warned.insert(span)
                {
                    diag::report(
                        db,
                        Diagnostic::warning(
                            span,
                            format!(
                                "the {furniture_name}'s `content` is not printed: \
                                 its `{item}` item takes its place"
                            ),
                        )
                        .with_hint(format!(
                            "set `content: none` on `page {furniture_name}`, or \
                             move its content into an item"
                        )),
                    );
                }
                items.push(item_style);
            }
            // The pieces each place prints, by their classes.
            let places = std::iter::once((None, style))
                .chain(items.iter().enumerate().map(|(i, s)| (Some(i), s)));
            let places: Vec<(Option<usize>, ComputedStyle)> =
                places.map(|(i, s)| (i, s.clone())).collect();
            for (item, place) in places {
                let content = place.value(&cascade.properties, content_id);
                let mut wanted = piece_classes(content);
                // A component's furniture function may print
                // pieces of any classes the rules style (D-1638-1): each
                // combination of them where they are few, else the
                // classes of each rule, and a piece of others takes the
                // style of the most of its classes there is.
                if calls_component(content) {
                    let mut named: Vec<EcoString> = Vec::new();
                    let mut sets: Vec<EcoString> = Vec::new();
                    // The classes a `:not(..)` of a rule leaves out.
                    let mut left_out: BTreeSet<EcoString> = BTreeSet::new();
                    for rule in cascade.rules.iter() {
                        let steps = &rule.selector.steps;
                        if super::rules::is_furniture_piece(steps)
                            && let Some((_, piece)) = steps.last()
                        {
                            let classes: Vec<&str> =
                                piece.classes.iter().map(EcoString::as_str).collect();
                            sets.push(class_set(&classes.join(" ")));
                            left_out.extend(
                                piece
                                    .negated()
                                    .filter(|n| !n.classes.is_empty())
                                    .map(|n| EcoString::from(n.classes.join(" "))),
                            );
                            for class in piece.tested_classes() {
                                if !named.contains(class) {
                                    named.push(class.clone());
                                }
                            }
                        }
                    }
                    named.sort_unstable();
                    if named.len() <= PIECE_CLASS_SETS {
                        sets = (1..1usize << named.len())
                            .map(|mask| {
                                let chosen: Vec<&str> = named
                                    .iter()
                                    .enumerate()
                                    .filter(|(i, _)| mask & (1 << i) != 0)
                                    .map(|(_, c)| c.as_str())
                                    .collect();
                                EcoString::from(chosen.join(" "))
                            })
                            .collect();
                    } else {
                        // What one rule leaves out may be of the classes of
                        // another, whose style alone would take the rule
                        // (`piece:not(.stamp)`, `piece.num`).
                        let named_sets = sets.clone();
                        for out in &left_out {
                            for own in &named_sets {
                                sets.push(class_set(&format!("{own} {out}")));
                            }
                        }
                        sets.extend(left_out.iter().map(|out| class_set(out)));
                    }
                    // And a piece of no class, or of classes no rule
                    // names, which `page footer piece` rules style.
                    sets.push(EcoString::new());
                    for classes in sets {
                        if !wanted.contains(&classes) {
                            wanted.push(classes);
                        }
                    }
                }
                for classes in wanted {
                    if parts
                        .pieces
                        .iter()
                        .any(|p| p.footer == in_footer && p.item == item && p.classes == classes)
                    {
                        continue;
                    }
                    let context = match item {
                        None => furniture_context,
                        Some(i) => {
                            let mut view = super::rules::page_view();
                            view.subject.name = NodeName::Part(
                                Name::new(super::rules::FURNITURE_ITEMS[i]).expect("a name"),
                            );
                            ContextKey::new(db, view, Some(furniture_context))
                        }
                    };
                    let class_list = classes.split_whitespace().map(EcoString::from).collect();
                    let (piece, _) = compute_part(
                        self,
                        super::rules::FURNITURE_PIECE,
                        class_list,
                        context,
                        &place,
                    );
                    parts.pieces.push(PieceStyle {
                        footer: in_footer,
                        item,
                        classes,
                        style: piece,
                    });
                }
            }
            if in_footer {
                parts.footer = items;
            } else {
                parts.header = items;
            }
        }
        self.furniture_drawings([&header, &footer], page_context, &mut parts);
        if let Computed::Drawn(_, declaration) = page.get(&cascade.properties, content_id)
            && let Some(warned) = warned
            && warned.insert(declaration.span())
        {
            diag::report(
                db,
                Diagnostic::warning(
                    declaration.span(),
                    "a blank page's `content` prints text only: its drawings are left out",
                )
                .with_hint("draw on the page with `backdrop`, or in its header or footer"),
            );
        }
        // The words they print, each in the language of its text
        // (D-2127-1).
        let header = self.with_words(&header, None, Some((&parts, false, None)));
        let footer = self.with_words(&footer, None, Some((&parts, true, None)));
        for in_footer in [false, true] {
            let items = if in_footer {
                &parts.footer
            } else {
                &parts.header
            };
            let items = (items.iter().enumerate())
                .map(|(i, item)| self.with_words(item, None, Some((&parts, in_footer, Some(i)))))
                .collect();
            if in_footer {
                parts.footer = items;
            } else {
                parts.header = items;
            }
        }
        (header, footer, backdrop, parts)
    }

    /// `style`, of page furniture, with each `word(..)` of its `content`
    /// the word in the language of its text (D-2127-1): in a piece, that of
    /// the piece's style, which `place` finds among a master's by whether it
    /// is in the footer and in which item; else that of `lang`, or of
    /// `style` where it is `None`.
    fn with_words(
        &self,
        style: &ComputedStyle,
        lang: Option<&Lang>,
        place: Option<(&FurnitureParts, bool, Option<usize>)>,
    ) -> ComputedStyle {
        use folio_component::Value;
        let props = &self.cascade.properties;
        let id = super::builtin(props, "content");
        let is_word = |value: &Value| matches!(value, Value::Call(name, _) if name.as_str() == folio_component::WORD_FURNITURE);
        fn items(value: &Value) -> &[Value] {
            match value {
                Value::Array(items) => items.as_slice(),
                single => std::slice::from_ref(single),
            }
        }
        fn piece(value: &Value) -> Option<(&Name, &[Value])> {
            match value {
                Value::Call(name, args) if name.as_str() == super::rules::FURNITURE_PIECE => {
                    Some((name, args))
                }
                _ => None,
            }
        }
        let computed = style.get(props, id);
        let Some(value) = computed.value() else {
            return style.clone();
        };
        let holds = items(value).iter().any(|item| {
            is_word(item)
                || piece(item)
                    .and_then(|(_, args)| args.first())
                    .is_some_and(|held| items(held).iter().any(is_word))
        });
        if !holds {
            return style.clone();
        }
        let own = lang.cloned().unwrap_or_else(|| self.language(style));
        // `value` with its own words set in `lang`.
        let set = |value: &Value, lang: &Lang| {
            let one = |item: &Value| match item {
                Value::Call(_, args) if is_word(item) => {
                    Value::Str(self.furniture_word(args, lang).unwrap_or_default())
                }
                other => other.clone(),
            };
            match value {
                Value::Array(items) => Value::Array(items.iter().map(one).collect()),
                single => one(single),
            }
        };
        let in_pieces = |item: &Value| {
            let Some((name, [held, rest @ ..])) = piece(item) else {
                return item.clone();
            };
            let classes = match rest.first() {
                Some(Value::Str(classes)) => classes.as_str(),
                _ => "",
            };
            let lang = place
                .and_then(|(parts, footer, item)| parts.piece(footer, item, classes))
                .map_or_else(|| own.clone(), |style| self.language(style));
            let args = std::iter::once(set(held, &lang)).chain(rest.iter().cloned());
            Value::Call(name.clone(), args.collect())
        };
        let value = match set(value, &own) {
            Value::Array(items) => Value::Array(items.iter().map(in_pieces).collect()),
            single => in_pieces(&single),
        };
        let computed = match computed {
            Computed::Drawn(_, declaration) => Computed::Drawn(value, declaration.clone()),
            _ => Computed::Value(value),
        };
        style.with_value(props, id, computed)
    }

    /// The word that `word(..)` in page furniture, with the arguments
    /// `args`, names in `lang` (D-2127-1): its key and, for a component's
    /// word, the component's namespace.
    fn furniture_word(&self, args: &[folio_component::Value], lang: &Lang) -> Option<EcoString> {
        use folio_component::Value;
        let [Value::Keyword(key), component @ ..] = args else {
            return None;
        };
        let word = match component.first() {
            Some(Value::Keyword(namespace)) => {
                let host = crate::db::component_host(self.db, self.build.project(self.db));
                let component =
                    (host.as_ref()?.components()).find(|c| c.manifest.namespace() == *namespace)?;
                crate::locale::component_word(component, lang, key.as_str())?
            }
            _ => crate::locale::word(lang, key.as_str())?,
        };
        Some(word.text.into())
    }

    /// The drawings of the graphic primitives in a master's header and
    /// footer, `furniture`, whose styles, items and pieces `parts` holds
    /// (D-2058-1), each styled below the header or footer, the item and
    /// the piece it stands in, by the rules that name them alone. `page`
    /// is the page's context.
    fn furniture_drawings(
        &mut self,
        furniture: [&ComputedStyle; 2],
        page: ContextKey<'a>,
        parts: &mut FurnitureParts,
    ) {
        use folio_component::Value;
        let db = self.db;
        let content_id = super::builtin(&self.cascade.properties, "content");
        let part = |name: &str, classes: EcoVec<EcoString>, cx: ContextKey<'a>| {
            let mut view = super::rules::page_view();
            view.subject.name = NodeName::Part(Name::new(name).expect("a name"));
            view.subject.classes = classes;
            ContextKey::new(db, view, Some(cx))
        };
        // The primitives written one after another in a list of items.
        let runs = |items: &[Value]| {
            let mut out: Vec<Vec<usize>> = Vec::new();
            let mut open = false;
            for item in items {
                let place = match item {
                    Value::Call(name, args)
                        if name.as_str() == folio_component::DRAWING_FURNITURE =>
                    {
                        match args.first() {
                            Some(Value::Int(n)) => usize::try_from(*n).ok(),
                            _ => None,
                        }
                    }
                    _ => None,
                };
                match (place, open.then(|| out.last_mut()).flatten()) {
                    (Some(n), Some(last)) => last.push(n),
                    (Some(n), None) => out.push(vec![n]),
                    (None, _) => {}
                }
                open = place.is_some();
            }
            out
        };
        let mut drawn = EcoVec::new();
        for (footer, own) in [(false, furniture[0]), (true, furniture[1])] {
            let of = part(
                super::rules::FURNITURE[usize::from(footer)],
                EcoVec::new(),
                page,
            );
            let items = if footer { &parts.footer } else { &parts.header };
            let places = std::iter::once((None, own))
                .chain(items.iter().enumerate().map(|(i, style)| (Some(i), style)));
            for (item, style) in places {
                let Computed::Drawn(value, declaration) =
                    style.get(&self.cascade.properties, content_id)
                else {
                    continue;
                };
                let cx = match item {
                    None => of,
                    Some(i) => part(super::rules::FURNITURE_ITEMS[i], EcoVec::new(), of),
                };
                let shown = match value {
                    Value::Array(items) => items.as_slice(),
                    single => std::slice::from_ref(single),
                };
                // Those of the line itself, then those in its pieces.
                let mut groups: Vec<(Vec<usize>, ComputedStyle, ContextKey<'a>)> = runs(shown)
                    .into_iter()
                    .map(|run| (run, style.clone(), cx))
                    .collect();
                for piece in shown {
                    let Value::Call(name, args) = piece else {
                        continue;
                    };
                    if name.as_str() != super::rules::FURNITURE_PIECE {
                        continue;
                    }
                    let classes = match args.get(1) {
                        Some(Value::Str(classes)) => classes.as_str(),
                        _ => "",
                    };
                    let held = match args.first() {
                        Some(Value::Array(items)) => items.as_slice(),
                        Some(single) => std::slice::from_ref(single),
                        None => &[],
                    };
                    let piece_style = parts.piece(footer, item, classes).unwrap_or(style);
                    let names = class_set(classes)
                        .split_whitespace()
                        .map(EcoString::from)
                        .collect();
                    let piece_cx = part(super::rules::FURNITURE_PIECE, names, cx);
                    groups.extend(
                        runs(held)
                            .into_iter()
                            .map(|run| (run, piece_style.clone(), piece_cx)),
                    );
                }
                if groups.is_empty() {
                    continue;
                }
                let graphics = self.furniture_graphics(declaration, style);
                for (run, style, cx) in groups {
                    let first = run[0];
                    let element = Element {
                        name: QualifiedName::unqualified(Name::new("doc").expect("a name")),
                        kind: folio_component::ElementKind::Block,
                        fields: crate::eval::Dict::new(),
                        label: None,
                        span: declaration.span(),
                        location: Location::DETACHED,
                        origin: crate::locate::Origin::ROOT,
                    };
                    self.in_furniture = true;
                    let drawings = template::furniture_expanded(
                        self,
                        &graphics,
                        &run,
                        &element,
                        &style,
                        Some(cx),
                    );
                    self.in_furniture = false;
                    if !drawings.is_empty() {
                        drawn.push(FurnitureDrawing {
                            footer,
                            item,
                            first,
                            drawings,
                        });
                    }
                }
            }
        }
        parts.drawings = drawn;
    }

    /// The graphic primitives of a `content` declaration compiled, in the
    /// tokens a slide sets where `style` is of its furniture (D-1638-1).
    fn furniture_graphics(
        &mut self,
        declaration: &SyntaxNode,
        style: &ComputedStyle,
    ) -> Arc<template::FurnitureGraphics> {
        let key = (declaration.clone(), style.tokens().cloned());
        if let Some(found) = self.furniture_graphics.get(&key) {
            return found.clone();
        }
        let (file, sheet) = match self.component_sheet_of(declaration) {
            Some((namespace, sheet)) => (
                ProjectPath::new(&format!("folio-component-{namespace}.fsty"))
                    .expect("a valid project path"),
                Some(sheet),
            ),
            None => (self.build.file_of(self.db, declaration.span()), None),
        };
        let values = Values::new(self.compiler.values, file)
            .in_sheet(sheet)
            .in_scope(key.1.clone());
        let compile = template::Compile {
            db: self.db,
            values: &values,
            schema: None,
            applies: true,
        };
        let compiled = Arc::new(template::furniture_drawings(&compile, declaration));
        self.furniture_graphics.insert(key, compiled.clone());
        compiled
    }

    /// A walker of a build's document, placing every grid's blocks in
    /// columns when `columns`, and recording the `font` declarations that
    /// set elements' fonts when `fonts` ([`style_build`]).
    fn new(
        db: &'a dyn Db,
        build: Build<'a>,
        cascade: &'a Cascade,
        compiler: &'a Compiler<'a>,
        fonts: bool,
        columns: bool,
    ) -> Self {
        Walker {
            db,
            build,
            cascade,
            compiler,
            compiled: HashMap::new(),
            step_rules: EcoVec::new(),
            state_rules: EcoVec::new(),
            styler: Styler::new_shared(&cascade.properties, db.style_interner()),
            memo: crate::hash::FastMap::default(),
            scopes: HashMap::new(),
            token_uses: HashMap::new(),
            scoped_values: HashMap::new(),
            scoped_templates: HashMap::new(),
            font_declarations: EcoVec::new(),
            record_fonts: fonts,
            scoped: Vec::new(),
            scoped_needs: Needs::default(),
            scoped_chain: Vec::new(),
            has_scoped: false,
            marks: cascade.names_part(MARKER_PART),
            order: 0,
            root_style: None,
            default_lang: {
                let manifest = build.project(db).manifest(db);
                Lang::new(manifest.project.lang.v.as_str()).unwrap_or_else(Lang::english)
            },
            variant: build.variant(db).clone(),
            // None for a build styled without its target's overlays: no
            // target-scoped rule, override or hint applies (SPEC §6.1).
            target: (!build.untargeted(db)).then(|| build.target(db)),
            expansions: HashMap::new(),
            trailers: HashMap::new(),
            backdrops: HashMap::new(),
            furniture_graphics: HashMap::new(),
            in_furniture: false,
            backdrop_deck: (None, EcoVec::new()),
            unknown_templates: HashSet::new(),
            cell_places: HashMap::new(),
            placed_in_order: Vec::new(),
            place_all: columns,
            probe_hidden: HashSet::new(),
            ranks: Default::default(),
            dropped: false,
            blocks: false,
            fixed: None,
            step_decls: None,
            reuse: None,
            explain: false,
            explained: RecordedStyles::default(),
            originals: HashMap::new(),
            drawn: HashSet::new(),
        }
    }
}

/// What styling a block by its own query depends on ([`styled_block`]).
#[salsa::interned(debug)]
struct BlockKey<'db> {
    #[returns(copy)]
    build: Build<'db>,
    /// The block.
    #[returns(ref)]
    element: Element,
    /// Its view as the subject, among its siblings.
    #[returns(ref)]
    subject: NodeView,
    /// Its view as context, among its siblings.
    #[returns(ref)]
    context_view: NodeView,
    /// The views of its ancestors.
    #[returns(copy)]
    context: Option<ContextKey<'db>>,
    /// Its parent's style.
    #[returns(ref)]
    parent: ComputedStyle,
    /// The style of the `doc` element, which footnotes' notes inherit.
    #[returns(ref)]
    root: Option<ComputedStyle>,
    /// Whether the build drops it ([`Walker::dropped`]).
    #[returns(copy)]
    dropped: bool,
}

/// A block styled by its own query: its node, with what the walk records
/// of it.
#[derive(Debug, Clone, Eq, PartialEq)]
struct StyledBlock {
    node: StyledNode,
    /// Its [`font_declarations`], in document order.
    fonts: EcoVec<(Location, Span)>,
    /// What it gives once per build ([`Compiler::hold_once`]).
    held: EcoVec<(Once, Diagnostic)>,
    /// The groups and styles its styler used, which the build's styler
    /// takes in each time it reuses the block.
    used: Used,
}

/// Styles a section of the `doc` element as [`style_build`] would where it
/// stands, so that an edit elsewhere restyles none of it.
#[salsa::tracked(returns(ref))]
fn styled_block<'db>(db: &'db dyn Db, key: BlockKey<'db>) -> StyledBlock {
    let build = key.build(db);
    let project = build.project(db);
    let cascade = cascade(db, build);
    let tokens = cascade.tokens();
    let compiler = Compiler::for_cascade(db, project, cascade, &tokens);
    compiler.hold_once();
    let mut walker = Walker::new(db, build, cascade, &compiler, true, false);
    walker.root_style = key.root(db).clone();
    walker.dropped = key.dropped(db);
    let element = key.element(db);
    let siblings = [Child::Element(element)];
    walker.fixed = Some((
        siblings_key(&siblings),
        key.subject(db).clone(),
        key.context_view(db).clone(),
    ));
    let owner = (element.span, element.location);
    let node = walker.node(&siblings, 0, key.context(db), Some(key.parent(db)), owner);
    let used = walker.styler.finish_nested();
    let fonts = walker.font_declarations;
    StyledBlock {
        node,
        fonts,
        held: compiler.take_held().into_iter().collect(),
        used,
    }
}

/// A child of a node: an element of its body, or a part.
#[derive(Copy, Clone)]
pub(crate) enum Child<'a> {
    Element(&'a Element),
    Part(&'a str, &'a Content),
}

impl<'a> Child<'a> {
    /// The children of this child.
    fn children(self) -> Vec<Child<'a>> {
        match self {
            Self::Element(element) => element_children(element),
            Self::Part(_, content) => content_elements(content).map(Child::Element).collect(),
        }
    }
}

/// The children of an element with their nodes in the styled tree
/// (`node` is the element's node), in the order of the element's fields.
/// Each is paired with its node by location, or by name for a part
/// ([`StyledChildren`]); a child without a node is left out.
pub(crate) fn styled_children<'a>(
    element: &'a Element,
    node: &'a StyledNode,
) -> Vec<(Child<'a>, &'a StyledNode)> {
    let mut styled = StyledChildren::new(node);
    element_children(element)
        .into_iter()
        .filter_map(|child| {
            let node = match child {
                Child::Element(element) => styled.element(element),
                Child::Part(name, _) => styled.part(&Name::new(name)?),
            }?;
            Some((child, node))
        })
        .collect()
}

/// The children of an element: the elements of its body, and a part for
/// each other content field, in the canonical order of its fields.
fn element_children(element: &Element) -> Vec<Child<'_>> {
    // A slide's own fields, and the document's, are what furniture prints,
    // not parts they show (D-1638-1, D-2053-1).
    let slide = element.name.namespace.is_none() && element.name.name.as_str() == "slide";
    let mut out = Vec::new();
    for (key, value) in element.fields.iter() {
        if (slide && key != BODY) || crate::model::is_doc_own_field(&element.name, key) {
            continue;
        }
        let Value::Content(content) = value else {
            continue;
        };
        if key == BODY {
            out.extend(content_elements(content).map(Child::Element));
        } else if Name::new(key).is_some() {
            out.push(Child::Part(key, content));
        }
    }
    out
}

pub(crate) fn content_elements(content: &Content) -> impl Iterator<Item = &Element> {
    content.nodes().iter().filter_map(|node| match node {
        Node::Element(element) => Some(element),
        _ => None,
    })
}

/// The scoped rules in an element's content, which apply to it.
fn own_rules(element: &Element) -> Vec<&SyntaxNode> {
    let mut out = Vec::new();
    for (_, value) in element.fields.iter() {
        if let Value::Content(content) = value {
            for node in content.nodes() {
                if let Node::Rule(rule) = node {
                    out.push(rule);
                }
            }
        }
    }
    out
}

/// Every scoped rule in the document.
fn collect_rules<'a>(element: &'a Element, out: &mut Vec<&'a SyntaxNode>) {
    out.extend(own_rules(element));
    for child in element_children(element) {
        collect_child_rules(child, out);
    }
}

fn collect_child_rules<'a>(child: Child<'a>, out: &mut Vec<&'a SyntaxNode>) {
    match child {
        Child::Element(element) => collect_rules(element, out),
        Child::Part(_, content) => {
            for element in content_elements(content) {
                collect_rules(element, out);
            }
        }
    }
}

/// What a computed style depends on: the parent's style, the matched rules
/// and the local declarations.
/// A node's parent style, rules and declarations, and whether it is a root
/// of `rem` lengths ([`Styler::set_rooting`]).
type MemoKey = (
    Option<ComputedStyle>,
    EcoVec<u32>,
    EcoVec<Decl>,
    bool,
    EcoVec<Option<u32>>,
);

/// A declaration of a step's `:step` rules or of state rules, with the
/// order of its rule: what its uses of tokens are found by where its span
/// is shared, as a component's default sheet's is ([`UseKey`]).
pub(crate) type StepDecl = (Option<u32>, Decl);

struct Walker<'a> {
    db: &'a dyn Db,
    build: Build<'a>,
    cascade: &'a Cascade,
    compiler: &'a Compiler<'a>,
    /// The scoped rules of the document that apply to the build, by the
    /// span of the scoped rule they were compiled from.
    compiled: HashMap<Span, Vec<Rule>>,
    /// The `:step` rules among them.
    step_rules: EcoVec<StepRule>,
    /// The rules on component states among them.
    state_rules: EcoVec<StateRule>,
    styler: Styler<'a>,
    /// Computed styles by parent style and declarations, with the `font`
    /// declaration among them that the style takes, if any.
    memo: crate::hash::FastMap<MemoKey, (ComputedStyle, Option<Span>)>,
    /// The tokens set for the subtree of a node, by its parent's and the
    /// rules it matches that set tokens (D-1636-1).
    scopes: HashMap<ScopeKey, Arc<TokenScope>>,
    /// The tokens each declaration that uses tokens uses, by its span.
    token_uses: HashMap<UseKey, Arc<BTreeSet<EcoString>>>,
    /// The values of declarations at nodes whose subtree sets tokens they
    /// use, by their span and the tokens set.
    scoped_values: HashMap<(UseKey, Arc<TokenScope>), Option<DeclValue>>,
    /// The render templates that use tokens, compiled again for the
    /// subtrees that set tokens, by the template's span (D-1636-1).
    scoped_templates: HashMap<(TemplateKey, Arc<TokenScope>), Option<Arc<Template>>>,
    /// [`font_declarations`], recorded when `record_fonts`.
    font_declarations: EcoVec<(Location, Span)>,
    record_fonts: bool,
    /// The scoped rules in effect: those of the elements being walked.
    scoped: Vec<Rule>,
    /// What the scoped rules of the document need to see.
    scoped_needs: Needs,
    /// The views of the ancestors for scoped rules, nearest last.
    scoped_chain: Vec<NodeView>,
    /// Whether the document has scoped rules.
    has_scoped: bool,
    /// Whether a rule of the build or a scoped rule styles markers
    /// ([`MARKER_PART`]): elements have the part only then.
    marks: bool,
    /// The document order of scoped rules.
    order: u32,
    /// The computed style of the `doc` element, which the notes of
    /// footnotes inherit from, but for `lang`, and `font` in another
    /// language ([`NOTE_PART`]).
    root_style: Option<ComputedStyle>,
    /// The manifest's language, which `lang: auto` stands for.
    default_lang: Lang,
    variant: Option<Name>,
    /// The target whose scoped rules, overrides and hints apply; `None`
    /// for a build styled without its target's overlays.
    target: Option<Target>,
    /// Expanded templates, by template, element context, style and the
    /// values of the fields the template reads.
    expansions: HashMap<ExpansionKey<'a>, Arc<Expansion>>,
    /// The `trailer` declarations compiled, by declaration, element and
    /// the component whose default sheet declares it, if one does.
    trailers: HashMap<TrailerKey, Option<Arc<Template>>>,
    /// The `backdrop` declarations of page masters compiled.
    backdrops: super::page_backdrop::Compiled,
    /// The graphic primitives of page furniture compiled, by the `content`
    /// they are in and the tokens a slide sets (D-2058-1).
    furniture_graphics:
        HashMap<(SyntaxNode, Option<Arc<TokenScope>>), Arc<template::FurnitureGraphics>>,
    /// Whether the nodes styled are the primitives of page furniture, which
    /// rules that name the page's header or footer alone reach.
    in_furniture: bool,
    /// The deck section of the slide whose backdrop is drawn, and the deck's
    /// sections' titles (D-1638-2): none and empty but for a slide's.
    backdrop_deck: (Option<usize>, EcoVec<EcoString>),
    /// The templates asked for by a name no template of the element has,
    /// reported once each: element and name.
    unknown_templates: HashSet<(QualifiedName, EcoString)>,
    /// Where each block of a grid starts, by its location: what
    /// `:nth-col(n)`, `:nth-row(n)` and `:header` test (SPEC §5.1, §7.4).
    cell_places: HashMap<Location, CellPlace>,
    /// The blocks of [`Self::cell_places`], in the order they were first
    /// placed ([`cell_places`]).
    placed_in_order: Vec<Location>,
    /// Whether every grid's blocks are placed, whether or not a
    /// rule tests them ([`cell_places`]).
    place_all: bool,
    /// The blocks of grids that the probe of `place_cells` hides, by
    /// location: they take no column, and they are matched as the probe
    /// matched them, with no columns for their previous siblings either,
    /// so that they stay hidden (#753).
    probe_hidden: HashSet<Location>,
    /// The lists of siblings being styled, innermost last, by the address
    /// and length of their storage, each with the rank of each child among
    /// the children selectors count with it once counted ([`Self::rank`]).
    /// A list is here only while the walk holds it, so no other list has
    /// its address (#803).
    ranks: std::cell::RefCell<Vec<HeldRanks>>,
    /// Whether the build drops the nodes being walked, as far as the style
    /// stage can tell before Select: an ancestor is an `#in-variant` of
    /// another variant or an `#except-variant` of this one, or computes
    /// `display: none`. An unknown token in the `override` or hints of such
    /// a node is not reported (SPEC §5.4, #513).
    dropped: bool,
    /// Whether the sections of the `doc` element are styled by queries of
    /// their own ([`styled_block`]), so that an edit restyles only the
    /// section it is in: not where the document has scoped rules, nor where
    /// every grid's blocks are placed.
    blocks: bool,
    /// The views of the one element a block query styles, by the list of
    /// siblings that holds it: as its subject and as context, which its
    /// parent saw among its own siblings ([`styled_block`]).
    fixed: Option<(SiblingsKey, NodeView, NodeView)>,
    /// The declarations of a step's `:step` rules, by the element they
    /// match ([`styled_with_steps`]), each with its rule's order.
    step_decls: Option<HashMap<Location, EcoVec<StepDecl>>>,

    /// The nodes of the style stage's tree, by element, and the elements to
    /// style again: any other element keeps its node ([`styled_with_steps`]).
    reuse: Option<(HashMap<Location, &'a StyledNode>, HashSet<Location>)>,
    /// Whether the walk records what each element's style was computed
    /// from ([`explain_walk`]), and what it recorded.
    explain: bool,
    explained: RecordedStyles,
    /// The generated instances as written, by location, whose children
    /// `:has` sees: what their generators drew is not (SPEC §3.2).
    originals: HashMap<Location, &'a Element>,
    /// The elements generators drew, by location, which count among
    /// themselves alone for positions ([`Self::kind`]).
    drawn: HashSet<Location>,
}

/// What an expansion depends on.
type ExpansionKey<'a> = (
    *const Template,
    Option<ContextKey<'a>>,
    ComputedStyle,
    EcoVec<Value>,
);

impl<'a> Walker<'a> {
    fn root(&mut self, root: &Element) -> StyledNode {
        let siblings = [Child::Element(root)];
        self.node(&siblings, 0, None, None, (root.span, root.location))
    }

    /// Styles the child `i` of `siblings`, with the context of its parent;
    /// `owner` is the span and location of the element whose children they
    /// are.
    fn node(
        &mut self,
        siblings: &[Child<'_>],
        i: usize,
        context: Option<ContextKey<'a>>,
        parent: Option<&ComputedStyle>,
        owner: (Span, Location),
    ) -> StyledNode {
        let needs = &self.cascade.needs;
        let child = siblings[i];
        let (span, location) = match child {
            Child::Element(element) => (element.span, element.location),
            Child::Part(..) => owner,
        };
        // An element no rule of a step reaches keeps its node.
        if let (Some((reuse, affected)), Child::Element(_)) = (&self.reuse, child)
            && !affected.contains(&location)
            && let Some(node) = reuse.get(&location)
        {
            return StyledNode::clone(node);
        }
        let view = self.view(siblings, i, Role::Subject, needs);
        let key = MatchKey::new(self.db, self.build, view, context);
        let matched = match_node(self.db, key).clone();

        // Scoped rules of this element apply to it and its descendants.
        let mark = self.scoped.len();
        if let Child::Element(element) = child {
            for node in own_rules(element) {
                if let Some(rules) = self.compiled.get(&node.span()) {
                    self.scoped.extend(rules.iter().cloned());
                }
            }
        }

        let mut local = if self.scoped.is_empty() {
            EcoVec::new()
        } else {
            self.scoped_decls(&self.view(siblings, i, Role::Subject, &self.scoped_needs))
        };
        // Whether the build keeps the element, as far as can be told: its
        // own `display` is first the rules', before the declarations it
        // makes for itself. Asked only of an element whose own
        // declarations name tokens.
        let kept = match child {
            Child::Element(element) => !self.dropped && self.kept(element),
            Child::Part(..) => true,
        };
        let ruled_out = match child {
            Child::Element(element) if kept && names_tokens(element) => {
                let ruled = self.compute(parent, &matched, &local);
                self.displays_none(&ruled)
            }
            _ => false,
        };
        // A step's `:step` rules (SPEC §10.2), above the rules that match
        // and below the element's own declarations, with their rules'
        // orders, by which their uses of tokens are found (#1661).
        let mut orders: EcoVec<Option<u32>> = EcoVec::new();
        if let (Some(steps), Child::Element(element)) = (&self.step_decls, child)
            && let Some(decls) = steps.get(&element.location)
        {
            orders = local.iter().map(|_| None).collect();
            orders.extend(decls.iter().map(|(order, _)| *order));
            local.extend(decls.iter().map(|(_, decl)| decl.clone()));
        }
        let mut own = match child {
            Child::Element(element) => self.inline(element, kept && !ruled_out),
            Child::Part(..) => Vec::new(),
        };
        let before_own = local.len();
        local.extend(own.iter().cloned());
        let (mut style, mut font) = self.compute_ordered(parent, &matched, &local, &orders);
        // An element the rules hide that shows itself again, by its own
        // `display`, is kept: its declarations are checked after all.
        if let Child::Element(element) = child
            && ruled_out
            && !self.displays_none(&style)
        {
            own = self.inline(element, true);
            local.truncate(before_own);
            local.extend(own.iter().cloned());
            (style, font) = self.compute_ordered(parent, &matched, &local, &orders);
        }
        // In a build of slides, the `doc` element takes the style of the
        // `body` placeholder of the deck's slide master, a slide on another
        // master that of its master's, and a slide's title that of its
        // master's `title` placeholder, where the master stands in the
        // cascade (SPEC §11.3). Masters that style nothing cost no look at
        // a property (#967). A slide on another master is a root of `rem`
        // lengths, as the document is (D-1635-1).
        let mut own_master = false;
        let placeholder = if self.cascade.slide_placeholders.iter().all(|m| m.is_empty()) {
            EcoVec::new()
        } else if context.is_none() {
            // The deck of a handout is styled as a deck (SPEC §10.4).
            if self.build.deck(self.db) || is_deck(self.db, self.build, &style, self.props()) {
                let deck = slide_master(&style, self.props());
                self.cascade
                    .placeholders_of(deck, deck)
                    .map_or_else(EcoVec::new, |m| m.body.clone())
            } else {
                EcoVec::new()
            }
        } else if let Some(root) = self.root_style.as_ref().filter(|root| {
            self.build.deck(self.db) || is_deck(self.db, self.build, root, self.props())
        }) {
            let props = self.props();
            let deck = slide_master(root, props);
            let master = self
                .cascade
                .placeholders_of(slide_master(&style, props), deck);
            let mut rules = EcoVec::new();
            // A node whose master is not its parent's, such as a slide on
            // another master than the deck's, takes its master's body.
            let above = self
                .cascade
                .placeholders_of(parent.and_then(|p| slide_master(p, props)), deck);
            if let Some(master) = master
                && above.map(|m| &m.name) != Some(&master.name)
            {
                rules.extend(master.body.iter().copied());
                own_master = true;
            }
            if is_slide_title(&style, props)
                && let Some(master) = master
            {
                rules.extend(master.title.iter().copied());
            }
            rules
        } else {
            EcoVec::new()
        };
        if !placeholder.is_empty() || own_master {
            let mut with: EcoVec<u32> = matched.iter().copied().collect();
            with.extend(placeholder.iter().copied());
            with.make_mut().sort_unstable();
            self.styler.set_rooting(own_master);
            (style, font) = self.compute_ordered(parent, &with, &local, &orders);
            self.styler.set_rooting(false);
        }
        if let (Child::Element(_), Some(font)) = (child, font) {
            self.font_declarations.push((location, font));
        }
        if self.explain
            && matches!(child, Child::Element(_))
            && !self.explained.contains_key(&location)
        {
            let mut rules = matched.clone();
            if !placeholder.is_empty() {
                rules.extend(placeholder.iter().copied());
                rules.make_mut().sort_unstable();
            }
            // The scoped rule each declaration of content comes from: those
            // of the scoped rules that match come first, in their order.
            let mut scoped: Vec<Option<Rule>> = Vec::new();
            if !self.scoped.is_empty() {
                let view = self.view(siblings, i, Role::Subject, &self.scoped_needs);
                for rule in self.scoped_hits(&view) {
                    scoped.extend(rule.declarations.iter().map(|_| Some(rule.clone())));
                }
            }
            scoped.resize(local.len(), None);
            self.explained.insert(
                location,
                Recorded {
                    parent: parent.cloned(),
                    rules,
                    local: local.clone(),
                    scoped,
                    style: style.clone(),
                },
            );
        }
        // What this node holds is dropped with it.
        let dropped_above = self.dropped;
        self.dropped = dropped_above
            || matches!(child, Child::Element(element) if !self.kept(element))
            || self.displays_none(&style);
        if context.is_none() {
            self.root_style = Some(style.clone());
        }
        // A footnote's note inherits from the document, not from its
        // anchor, so that every note on a page looks alike, but keeps the
        // language of the passage it is anchored in, and the passage's font
        // where that is another language than the document's; the footnote
        // itself, which styles the marker at its anchor, inherits from the
        // anchor (SPEC §7.8, D-327-1, D-327-3, D-327-4, D-327-5).
        let note = match child {
            Child::Element(element) if is_footnote(element) => {
                let base = match (self.root_style.clone(), parent) {
                    (Some(root), Some(anchor)) => {
                        let mut kept = vec![builtin_id!("lang")];
                        if !same_language(&self.language(anchor), &self.language(&root)) {
                            kept.push(builtin_id!("font"));
                        }
                        Some(self.styler.adopt(&root, anchor, &kept))
                    }
                    (root, _) => root,
                };
                Some(self.compute(base.as_ref(), &matched, &local))
            }
            _ => None,
        };
        let inherited = note.as_ref().unwrap_or(&style);

        // The children, with this node as their context. A leaf has none,
        // so its context is neither seen nor interned.
        let grandchildren = child.children();
        self.ranks
            .borrow_mut()
            .push((siblings_key(&grandchildren), None));
        let has_children = !grandchildren.is_empty();
        let child_context = has_children.then(|| {
            let view = self.view(siblings, i, Role::Context, needs);
            ContextKey::new(self.db, view, context)
        });
        let scoped_view = (self.has_scoped && has_children)
            .then(|| self.view(siblings, i, Role::Context, &self.scoped_needs));
        if let Some(view) = &scoped_view {
            self.scoped_chain.push(view.clone());
        }
        // The grid's view is in the scoped chain, so that the probe of its
        // blocks matches the scoped rules of content as their styling does
        // (#787).
        if let Child::Element(element) = child
            && is_grid(element)
            && (self.place_all || self.cascade.needs.any_cell() || self.scoped_needs.any_cell())
        {
            let header_rows = match element.field("header-rows") {
                Some(Value::Int(n)) => usize::try_from(*n).unwrap_or(0),
                _ => 0,
            };
            self.place_cells(&grandchildren, header_rows, inherited, child_context);
        }
        let blocks = self.blocks
            && self.scoped.is_empty()
            && matches!(child, Child::Element(element) if is_doc(element));
        let mut children: EcoVec<StyledNode> = (0..grandchildren.len())
            .map(|j| match grandchildren[j] {
                // A section of the document. The walk of a section styles
                // what it holds, sections too, sharing its memo of computed
                // styles among them: a walk is worth a query only for a
                // large part of the document.
                Child::Element(element) if blocks && is_section(element) => {
                    self.block(&grandchildren, j, element, child_context, inherited)
                }
                _ => {
                    let owner = (span, location);
                    self.node(&grandchildren, j, child_context, Some(inherited), owner)
                }
            })
            .collect();
        self.ranks.borrow_mut().pop();
        if scoped_view.is_some() {
            self.scoped_chain.pop();
        }
        self.scoped.truncate(mark);
        self.dropped = dropped_above;
        if let Child::Element(element) = child
            && holds_vector(element)
        {
            let owner = (span, location);
            children.push(self.vector_node(siblings, i, context, &style, &own, owner));
        }
        // An axis's ticks (SPEC §9.1), what stands for a missing image
        // (§7.2) and an element's marker (§4.5), as their parts.
        let parts: &[&str] = match child {
            Child::Element(element) if element.name.namespace.is_none() => {
                match element.name.name.as_str() {
                    "axis" => &[TICK_PART, MINOR_TICK_PART],
                    "image" if element.field(crate::eval::MISSING).is_some() => &[PLACEHOLDER_PART],
                    _ => &[],
                }
            }
            _ => &[],
        };
        let marked = self.marks && self.marked(child, &style);
        let parts = parts.iter().chain(marked.then_some(&MARKER_PART));
        let parts: Vec<&str> = parts.copied().collect();
        // The marker before a footnote's note, in the note's style.
        let mut note_marker = EcoVec::new();
        if !parts.is_empty() {
            let owner = (span, location);
            let view = self.view(siblings, i, Role::Context, &self.cascade.needs);
            let context = Some(ContextKey::new(self.db, view, context));
            // The element stands in the chain the scoped rules of content
            // match its parts against, as it does for its children.
            let scoped = !self.scoped.is_empty();
            if scoped {
                let view = self.view(siblings, i, Role::Context, &self.scoped_needs);
                self.scoped_chain.push(view);
            }
            for part in parts {
                children.push(self.virtual_part(part, context, &style, owner));
                if part == MARKER_PART
                    && let Some(note) = &note
                {
                    note_marker.push(self.virtual_part(part, context, note, owner));
                }
            }
            if scoped {
                self.scoped_chain.pop();
            }
        }
        if let Some(note) = note {
            children.push(StyledNode {
                name: NodeName::Part(Name::new(NOTE_PART).expect("an identifier")),
                span,
                location,
                style: note,
                children: note_marker,
                template: None,
                trailer: None,
            });
        }
        let template = match child {
            Child::Element(element) => {
                self.template(element, siblings, i, context, &style, &children)
            }
            Child::Part(..) => None,
        };
        let trailer = match child {
            Child::Element(element) => {
                self.trailer(element, siblings, i, context, &style, &children)
            }
            Child::Part(..) => None,
        };
        let style = match child {
            Child::Element(element) if self.gutter_void(element, &style) => {
                self.styler.reset(&style, builtin_id!("marker-position"))
            }
            _ => style,
        };

        StyledNode {
            name: name_of(child),
            span,
            location,
            style,
            children,
            template,
            trailer,
        }
    }

    /// Styles the block `i` of `siblings`, a section of the `doc` element,
    /// by its own query ([`styled_block`]), and takes in what the query
    /// recorded as this walk would have.
    fn block(
        &mut self,
        siblings: &[Child<'_>],
        i: usize,
        element: &Element,
        context: Option<ContextKey<'a>>,
        parent: &ComputedStyle,
    ) -> StyledNode {
        // The block's styler shares the groups and styles made so far.
        self.styler.publish();
        let needs = &self.cascade.needs;
        let key = BlockKey::new(
            self.db,
            self.build,
            element.clone(),
            self.view(siblings, i, Role::Subject, needs),
            self.view(siblings, i, Role::Context, needs),
            context,
            parent.clone(),
            self.root_style.clone(),
            self.dropped,
        );
        let block = styled_block(self.db, key);
        self.styler.take_in(&block.used);
        self.font_declarations.extend(block.fonts.iter().copied());
        if !block.held.is_empty() {
            self.compiler
                .held
                .borrow_mut()
                .get_or_insert_with(Vec::new)
                .extend(block.held.iter().cloned());
        }
        block.node.clone()
    }

    /// Whether `child`, whose style is `style`, may start with a marker
    /// that Resolve sets (SPEC §4.5): an element with a number or a marker
    /// of its own, and a caption, where a figure's stands. A display's
    /// numbers are not markers.
    fn marked(&self, child: Child<'_>, style: &ComputedStyle) -> bool {
        use folio_component::Value as V;
        let props = &self.cascade.properties;
        match child {
            Child::Part(name, _) => name == "caption",
            Child::Element(element) => {
                let builtin = |names: &[&str]| {
                    element.name.namespace.is_none() && names.contains(&element.name.name.as_str())
                };
                match style.value(props, builtin_id!("marker")) {
                    Some(V::None) => false,
                    Some(V::Str(_)) => !builtin(&["figure", "marginfigure"]),
                    _ if builtin(&["figure", "marginfigure", "math"]) => false,
                    // An item takes its enum's pattern.
                    _ if builtin(&["enum-item"]) => true,
                    _ => matches!(
                        style.value(props, builtin_id!("numbering")),
                        Some(V::Str(_))
                    ),
                }
            }
        }
    }

    /// Whether the gutter that `style` hangs an element's marker in holds
    /// nothing: a template with a body sets no marker, and says itself where
    /// what it shows stands, the number too (SPEC §4.5, §5.3, D-1924-1). So
    /// it is in a variant that keeps the element's space alone, but not where
    /// a placeholder's text takes the element's place, beside its marker.
    fn gutter_void(&self, element: &Element, style: &ComputedStyle) -> bool {
        let cascade = self.cascade;
        let hangs = match style.value(&cascade.properties, builtin_id!("marker-position")) {
            Some(folio_component::Value::Keyword(k)) => k.as_str() == "hanging",
            Some(folio_component::Value::Array(_)) => true,
            _ => false,
        };
        let replaced = matches!(
            style.value(&cascade.properties, builtin_id!("display")),
            Some(value) if !matches!(
                value,
                folio_component::Value::Auto | folio_component::Value::Keyword(_)
            )
        );
        hangs
            && !replaced
            && self
                .template_name(style)
                .and_then(|name| {
                    template::choose(&cascade.templates, &element.name, name.as_deref())
                })
                .is_some_and(|template| template.has_body())
    }

    /// The name of the template that `style` asks for, `None` inside for the
    /// default one; `None` where it asks for none.
    fn template_name(&self, style: &ComputedStyle) -> Option<Option<EcoString>> {
        match style.value(&self.cascade.properties, builtin_id!("template")) {
            // Most builds have no templates: `auto` asks for none then.
            Some(folio_component::Value::Auto) | None if self.cascade.templates.is_empty() => None,
            Some(folio_component::Value::Auto) | None => Some(None),
            Some(folio_component::Value::Keyword(name)) => Some(Some(name.as_str().into())),
            Some(folio_component::Value::Str(name)) => Some(Some(name.clone())),
            Some(_) => None,
        }
    }

    /// Whether the render template and the trailer of an element whose style
    /// is `style` are expanded: where the variant shows it, and where layout
    /// measures it as it would be shown, for the space that takes its place
    /// (SPEC §6.3, D-1953-1). One that a variant removes, replaces with a
    /// placeholder or with a space of a height of its own has none.
    fn expands(&self, element: &Element, style: &ComputedStyle) -> bool {
        let props = &self.cascade.properties;
        let space = match style.value(props, builtin_id!("display")) {
            None | Some(folio_component::Value::Auto) => return true,
            Some(folio_component::Value::Keyword(k)) => match k.as_str() {
                "block" | "inline" | "run-in" | "overlay" | "auto" => return true,
                "hidden" => SpaceKind::Hidden,
                "space" => SpaceKind::Sized,
                _ => return false,
            },
            Some(_) => return false,
        };
        is_block(element) && measures(space, style, props)
    }

    /// The render template of an element whose style is `style`, expanded
    /// (SPEC §5.3): the one its computed `template` chooses, if any.
    fn template(
        &mut self,
        element: &Element,
        siblings: &[Child<'_>],
        i: usize,
        context: Option<ContextKey<'a>>,
        style: &ComputedStyle,
        children: &[StyledNode],
    ) -> Option<Arc<Expansion>> {
        let cascade = self.cascade;
        let props = &cascade.properties;
        if !self.expands(element, style) {
            return None;
        }
        let name = self.template_name(style)?;
        let Some(chosen) = template::choose(&cascade.templates, &element.name, name.as_deref())
        else {
            if let Some(name) = name
                && self
                    .unknown_templates
                    .insert((element.name.clone(), name.clone()))
            {
                self.compiler.report_once(
                    Once::UnknownTemplate(element.name.clone(), name.clone()),
                    Diagnostic::warning(
                        element.span,
                        eco_format!(
                            "no template `{name}` renders `{}`, so it is shown without a template",
                            element.name
                        ),
                    )
                    .with_hint(eco_format!(
                        "declare one with `render {} as {name} {{ .. }}`",
                        element.name.name
                    )),
                );
            }
            return None;
        };
        // A template that uses tokens draws, in a subtree that sets some,
        // with their values there (D-1636-1).
        let chosen = match style.tokens() {
            Some(scope) if cascade.scoped_templates.contains_key(&template_key(chosen)) => {
                let chosen = chosen.clone();
                self.template_at_scope(&chosen, scope).unwrap_or(chosen)
            }
            _ => chosen.clone(),
        };
        let (removed, spaces) = hidden_parts(props, style, children, element);
        let fields = template::Fields {
            element,
            hidden: removed,
            spaces,
            computed: crate::aggregate::computed_fields(
                self.db,
                self.build,
                element,
                chosen.reads(),
            ),
        };
        // The element as its parts see it.
        let view = self.view(siblings, i, Role::Context, &cascade.needs);
        let cx = Some(ContextKey::new(self.db, view, context));
        let key = (
            Arc::as_ptr(&chosen),
            cx,
            style.clone(),
            template::read_fields(&chosen, &fields),
        );
        if let Some(expansion) = self.expansions.get(&key) {
            return Some(expansion.clone());
        }
        let expansion = Arc::new(template::expand(
            self,
            &chosen,
            &fields,
            style,
            cx,
            Expands::Template,
        ));
        self.expansions.insert(key, expansion.clone());
        Some(expansion)
    }

    /// The block trailer of an element whose style is `style`, expanded
    /// (SPEC §5.1, §5.2): the pieces its computed `trailer` gives, if any.
    /// A trailer shows with its element, and is measured with it
    /// ([`Self::expands`]).
    fn trailer(
        &mut self,
        element: &Element,
        siblings: &[Child<'_>],
        i: usize,
        context: Option<ContextKey<'a>>,
        style: &ComputedStyle,
        children: &[StyledNode],
    ) -> Option<Arc<Expansion>> {
        let cascade = self.cascade;
        let props = &cascade.properties;
        let Computed::Template(declaration) = style.get(props, builtin_id!("trailer")) else {
            return None;
        };
        let inline = matches!(
            style.value(props, builtin_id!("display")),
            Some(folio_component::Value::Keyword(k)) if k.as_str() == "inline"
        );
        if inline || !self.expands(element, style) {
            return None;
        }
        // A named template a project chooses shows what it places: the
        // trailer belongs to the element's own look, with or without its
        // default template.
        let named = match style.value(props, builtin_id!("template")) {
            Some(folio_component::Value::Keyword(name)) if name.as_str() != "none" => {
                Some(EcoString::from(name.as_str()))
            }
            Some(folio_component::Value::Str(name)) => Some(name.clone()),
            _ => None,
        };
        if let Some(name) = named
            && template::choose(&cascade.templates, &element.name, Some(&name)).is_some()
        {
            return None;
        }
        let declaration = declaration.clone();
        // A trailer a component's parsed default sheet declares is
        // compiled as that sheet's text: its tokens are the component's
        // and its errors name it (#784). A sheet compiled ahead of time
        // has no text, and was checked when it was compiled.
        let owner = self.component_sheet_of(&declaration);
        // A trailer that uses tokens is compiled again, quietly, for the
        // subtrees that set them (D-1636-1).
        let scope = style.tokens().filter(|_| has_token(&declaration)).cloned();
        let key = (
            declaration.clone(),
            element.name.clone(),
            owner.as_ref().map(|(namespace, _)| namespace.clone()),
            scope.clone(),
        );
        let compiled = match self.trailers.get(&key) {
            Some(compiled) => compiled.clone(),
            None => {
                let (file, sheet) = match owner {
                    Some((namespace, sheet)) => (
                        ProjectPath::new(&format!("folio-component-{namespace}.fsty"))
                            .expect("a valid project path"),
                        Some(sheet),
                    ),
                    None => (self.build.file_of(self.db, declaration.span()), None),
                };
                let mut values = Values::new(self.compiler.values, file)
                    .in_sheet(sheet)
                    .in_scope(scope.clone());
                if scope.is_some() {
                    values = values.quietly();
                }
                let project = self.build.project(self.db);
                let compiled = template::Compile {
                    db: self.db,
                    values: &values,
                    schema: crate::model::schema(self.db, project, &element.name),
                    applies: true,
                }
                .trailer(&declaration, element.name.clone())
                .map(Arc::new);
                self.trailers.insert(key, compiled.clone());
                compiled
            }
        }?;
        let (removed, spaces) = hidden_parts(props, style, children, element);
        let fields = template::Fields {
            element,
            hidden: removed,
            spaces,
            computed: crate::aggregate::computed_fields(
                self.db,
                self.build,
                element,
                compiled.reads(),
            ),
        };
        let view = self.view(siblings, i, Role::Context, &cascade.needs);
        let cx = Some(ContextKey::new(self.db, view, context));
        let key = (
            Arc::as_ptr(&compiled),
            cx,
            style.clone(),
            template::read_fields(&compiled, &fields),
        );
        if let Some(expansion) = self.expansions.get(&key) {
            return Some(expansion.clone());
        }
        let trailer = match style.value(props, builtin_id!("trailer-position")) {
            Some(folio_component::Value::Keyword(k)) if k.as_str() == "below" => Expands::Below,
            _ => Expands::Trailer,
        };
        let expansion = Arc::new(template::expand(
            self, &compiled, &fields, style, cx, trailer,
        ));
        self.expansions.insert(key, expansion.clone());
        Some(expansion)
    }

    /// The backdrop of a page master whose style is `page` (SPEC §7.1), seen
    /// by what it draws as `context`, on the document's first page or
    /// another, on the left or the right, mirrored there where the document
    /// is `two_sided`: its primitives styled below the page's part `backdrop`,
    /// by the rules that name the page alone, inheriting from `root`.
    fn page_backdrop(
        &mut self,
        page: &ComputedStyle,
        context: Option<ContextKey<'a>>,
        root: &ComputedStyle,
        first: bool,
        left: bool,
        two_sided: bool,
    ) -> Option<Arc<super::PageBackdrop>> {
        let props = &self.cascade.properties;
        let Computed::Template(declaration) = page.get(props, builtin_id!("backdrop")) else {
            return None;
        };
        let declaration = declaration.clone();
        let master = crate::layout::PageMaster::of(page, props);
        let on = super::BackdropPage {
            master: if two_sided && left {
                master.mirrored()
            } else {
                master
            },
            first,
            left,
            section: self.backdrop_deck.0,
            sections: self.backdrop_deck.1.clone(),
            scope: root.tokens().cloned(),
        };
        let key = (declaration, on);
        if !self.backdrops.contains_key(&key) {
            let (declaration, _) = &key;
            let (file, sheet) = match self.component_sheet_of(declaration) {
                Some((namespace, sheet)) => (
                    ProjectPath::new(&format!("folio-component-{namespace}.fsty"))
                        .expect("a valid project path"),
                    Some(sheet),
                ),
                None => (self.build.file_of(self.db, declaration.span()), None),
            };
            // A page rule sets no tokens; a slide's backdrop is drawn in
            // those the slide sets (D-1638-1). Its errors are reported,
            // those of a section's backdrop too: a build keeps each once.
            let (_, on) = &key;
            let values = Values::new(self.compiler.values, file)
                .in_sheet(sheet)
                .in_scope(on.scope.clone());
            let compiled = template::Compile {
                db: self.db,
                values: &values,
                schema: None,
                applies: true,
            }
            .backdrop(declaration, on.clone());
            self.backdrops.insert(key.clone(), compiled);
        }
        let compiled = self.backdrops[&key].clone();
        let part = NodeName::Part(Name::new(super::BACKDROP_PART).expect("an identifier"));
        let (style, context) = self.page_backdrop_part(part, EcoVec::new(), context, root);
        if template::displays_none(&style, &self.cascade.properties) {
            return None;
        }
        let mut items = EcoVec::new();
        self.page_backdrop_items(&compiled, context, &style, false, &mut items);
        (!items.is_empty()).then(|| Arc::new(super::PageBackdrop { items }))
    }

    /// The style of a part or primitive of a page's backdrop under `parent`,
    /// and the context of what it holds: only rules that name the page
    /// reach it, as its header and footer.
    fn page_backdrop_part(
        &mut self,
        name: NodeName,
        classes: EcoVec<EcoString>,
        context: Option<ContextKey<'a>>,
        parent: &ComputedStyle,
    ) -> (ComputedStyle, Option<ContextKey<'a>>) {
        let mut view = super::rules::page_view();
        view.subject.name = name;
        view.subject.classes = classes;
        let key = MatchKey::new(self.db, self.build, view.clone(), context);
        let matched: EcoVec<u32> = match_node(self.db, key)
            .iter()
            .copied()
            .filter(|&r| {
                super::page_backdrop::is_page_backdrop(
                    &self.cascade.rules[r as usize].selector.steps,
                )
            })
            .collect();
        let style = self.compute(Some(parent), &matched, &EcoVec::new());
        (style, Some(ContextKey::new(self.db, view, context)))
    }

    /// The primitives of a page's backdrop styled under `parent`, a group's in
    /// its place; `body` for those in a group placed in the body.
    fn page_backdrop_items(
        &mut self,
        items: &[template::BoxGraphic],
        context: Option<ContextKey<'a>>,
        parent: &ComputedStyle,
        body: bool,
        out: &mut EcoVec<super::PageBackdropDrawn>,
    ) {
        for (nth, graphic) in items.iter().enumerate() {
            let name = NodeName::Element(QualifiedName::unqualified(graphic.name.clone()));
            let (style, inner) =
                self.page_backdrop_part(name, graphic.classes.clone(), context, parent);
            if template::displays_none(&style, &self.cascade.properties) {
                continue;
            }
            let body = body || graphic.on_page.body;
            if matches!(graphic.geometry, template::BoxGeometry::Group) {
                self.page_backdrop_items(&graphic.children, inner, &style, body, out);
                continue;
            }
            let font = match style.value(&self.cascade.properties, builtin_id!("font-size")) {
                Some(folio_component::Value::Length(size)) => *size,
                _ => style.root_size(),
            };
            let sizes = super::Sizes {
                font,
                root: style.root_size(),
            };
            out.push(super::PageBackdropDrawn {
                name: graphic.name.clone(),
                geometry: template::absolute(&graphic.geometry, sizes),
                body,
                region: graphic.on_page.region.clone(),
                label: graphic
                    .on_page
                    .text
                    .clone()
                    .map(|text| (text, graphic.on_page.turn)),
                classes: graphic.classes.clone(),
                style,
                nth,
                span: graphic.span,
            });
        }
    }

    /// The part that styles the vectors of the `math` element at child `i`
    /// of `siblings` (see [`StyledNode`]): the element seen with the class
    /// `vector` added, in the element's own context, so that it matches
    /// every rule the element matches and the `math.vector` rules, and
    /// computed as a child of the element's `style`. The element's own
    /// declarations `own` ([`inline`](Self::inline)) apply to it as they do
    /// to the element, so a local override is not undone by a rule for
    /// `math`.
    fn vector_node(
        &mut self,
        siblings: &[Child<'_>],
        i: usize,
        context: Option<ContextKey<'a>>,
        style: &ComputedStyle,
        own: &[Decl],
        (span, location): (Span, Location),
    ) -> StyledNode {
        let vector = |mut view: NodeView| {
            view.subject.classes.push(VECTOR_PART.into());
            view
        };
        let needs = &self.cascade.needs;
        let view = vector(self.view(siblings, i, Role::Subject, needs));
        let key = MatchKey::new(self.db, self.build, view, context);
        let matched = match_node(self.db, key).clone();
        let mut local = if self.scoped.is_empty() {
            EcoVec::new()
        } else {
            self.scoped_decls(&vector(self.view(
                siblings,
                i,
                Role::Subject,
                &self.scoped_needs,
            )))
        };
        local.extend(own.iter().cloned());
        StyledNode {
            name: NodeName::Part(Name::new(VECTOR_PART).expect("an identifier")),
            span,
            location,
            style: self.compute(Some(style), &matched, &local),
            children: EcoVec::new(),
            template: None,
            trailer: None,
        }
    }

    /// A part of an element that no content field makes, such as an axis's
    /// ticks: matched as the part `name` of the element whose view as
    /// context is `context`, inheriting from its style `style`.
    fn virtual_part(
        &mut self,
        name: &str,
        context: Option<ContextKey<'a>>,
        style: &ComputedStyle,
        (span, location): (Span, Location),
    ) -> StyledNode {
        let mut view = super::rules::page_view();
        let part = NodeName::Part(Name::new(name).expect("an identifier"));
        view.subject.name = part.clone();
        let key = MatchKey::new(self.db, self.build, view.clone(), context);
        let matched = match_node(self.db, key).clone();
        let local = if self.scoped.is_empty() {
            EcoVec::new()
        } else {
            self.scoped_decls(&view)
        };
        StyledNode {
            name: part,
            span,
            location,
            style: self.compute(Some(style), &matched, &local),
            children: EcoVec::new(),
            template: None,
            trailer: None,
        }
    }

    fn compute(
        &mut self,
        parent: Option<&ComputedStyle>,
        matched: &EcoVec<u32>,
        local: &EcoVec<Decl>,
    ) -> ComputedStyle {
        self.compute_with_font(parent, matched, local).0
    }

    /// [`Self::compute`], with the `font` declaration the style takes, where
    /// the walk records them ([`font_declarations`]): the last among the
    /// declarations, as a later one replaces an earlier one.
    fn compute_with_font(
        &mut self,
        parent: Option<&ComputedStyle>,
        matched: &EcoVec<u32>,
        local: &EcoVec<Decl>,
    ) -> (ComputedStyle, Option<Span>) {
        self.compute_ordered(parent, matched, local, &EcoVec::new())
    }

    /// [`Self::compute_with_font`], with the rule order of each of the
    /// `local` declarations that come from a rule, by index: a step's or a
    /// state's (#1661), so that a subtree's tokens reach them.
    fn compute_ordered(
        &mut self,
        parent: Option<&ComputedStyle>,
        matched: &EcoVec<u32>,
        local: &EcoVec<Decl>,
        orders: &EcoVec<Option<u32>>,
    ) -> (ComputedStyle, Option<Span>) {
        let key = (
            parent.cloned(),
            matched.clone(),
            local.clone(),
            self.styler.rooting(),
            orders.clone(),
        );
        if let Some(found) = self.memo.get(&key) {
            return found.clone();
        }
        let cascade = self.cascade;
        let all = || {
            matched
                .iter()
                .flat_map(|&r| &cascade.rules[r as usize].declarations)
                .chain(local)
        };
        // The root takes the manifest's language below every declaration,
        // and `lang: auto` is that language too, so that blocks know their
        // direction (D-733-4).
        let tag = EcoString::from(self.default_lang.to_string());
        let project_lang = DeclValue::Value(Declared::Value(Value::Str(tag)));
        let lang = builtin_id!("lang");
        let is_auto = |d: &Decl| {
            d.prop == lang && matches!(&d.value, DeclValue::Value(Declared::Value(Value::Auto)))
        };
        // Where the rules around the node set tokens, the declarations
        // that use them take their values there (D-1636-1).
        let scope = self.scope_of(parent, matched);
        let scoped: Option<Vec<Decl>> = scope.clone().map(|scope| {
            let ordered = matched
                .iter()
                .flat_map(|&r| {
                    let rule = &cascade.rules[r as usize];
                    rule.declarations
                        .iter()
                        .map(|d| (Some(rule.priority.order), d))
                })
                .chain(
                    local
                        .iter()
                        .enumerate()
                        .map(|(i, d)| (orders.get(i).copied().flatten(), d)),
                );
            ordered
                .map(|(order, d)| match self.at_scope(d, order, &scope) {
                    Some(value) => Decl { value, ..d.clone() },
                    None => d.clone(),
                })
                .collect()
        });
        let decls: Vec<&Decl> = match &scoped {
            Some(decls) => decls.iter().collect(),
            None => all().collect(),
        };
        let style = self.styler.compute_in(
            parent,
            parent
                .is_none()
                .then_some((lang, &project_lang))
                .into_iter()
                .chain(decls.iter().map(|d| {
                    let value = if is_auto(d) { &project_lang } else { &d.value };
                    (d.prop, value)
                })),
            scope,
        );
        // The last `font` declaration sets the font where its value fits;
        // one that does not leaves the parent's (`Styler::fits`).
        let declared = if self.record_fonts {
            let font = builtin_id!("font");
            all()
                .rfind(|d| d.prop == font)
                .filter(|d| self.styler.fits(font, &d.value))
                .map(|d| d.span)
        } else {
            None
        };
        self.memo.insert(key, (style.clone(), declared));
        (style, declared)
    }

    /// A render template that uses tokens, compiled again with the values a
    /// subtree sets them to, quietly: its errors are reported where it is
    /// compiled for the whole build (D-1636-1). `None` after an error.
    fn template_at_scope(
        &mut self,
        chosen: &Arc<Template>,
        scope: &Arc<TokenScope>,
    ) -> Option<Arc<Template>> {
        let key = (template_key(chosen), scope.clone());
        if let Some(found) = self.scoped_templates.get(&key) {
            return found.clone();
        }
        let found = &self.cascade.scoped_templates[&key.0];
        let values = Values::new(self.compiler.values, found.file.clone())
            .in_scope(Some(scope.clone()))
            .quietly();
        let project = self.build.project(self.db);
        let compiled = found
            .node
            .cast::<ast::RenderBlock<'_>>()
            .and_then(|render| {
                template::Compile {
                    db: self.db,
                    values: &values,
                    schema: crate::model::schema(self.db, project, &chosen.element),
                    applies: true,
                }
                .template(render, chosen.element.clone(), chosen.priority)
                .map(Arc::new)
            });
        self.scoped_templates.insert(key, compiled.clone());
        compiled
    }

    /// The tokens set for the subtree of a node with a parent's style and
    /// the rules it matches: its parent's, with those the rules set, a
    /// rule of higher priority last, each evaluated with its parent's
    /// (SPEC §5.1, D-1636-1).
    fn scope_of(
        &mut self,
        parent: Option<&ComputedStyle>,
        matched: &EcoVec<u32>,
    ) -> Option<Arc<TokenScope>> {
        let around = parent.and_then(|p| p.tokens().cloned());
        let cascade = self.cascade;
        if cascade.scoped_tokens.is_empty() {
            return around;
        }
        let setting: Vec<u32> = matched
            .iter()
            .copied()
            .filter(|&r| {
                cascade
                    .scoped_tokens
                    .contains_key(&cascade.rules[r as usize].span)
            })
            .collect();
        if setting.is_empty() {
            return around;
        }
        let key = (around.clone(), setting);
        if let Some(found) = self.scopes.get(&key) {
            return Some(found.clone());
        }
        let mut scope = around.as_deref().cloned().unwrap_or_default();
        for &r in &key.1 {
            for token in &cascade.scoped_tokens[&cascade.rules[r as usize].span] {
                let Some(decl) = token.node.cast::<ast::TokenDecl<'_>>() else {
                    continue;
                };
                let values =
                    Values::new(self.compiler.values, token.file.clone()).in_scope(around.clone());
                // The definition the name stands for in the setting rule's
                // stylesheet, which only its uses as that sheet sees it take.
                let Some(def) = self.compiler.values.tokens.definition(&values, &token.name) else {
                    continue;
                };
                if let Some(value) = values.token_value_quietly(decl) {
                    scope.insert(token.name.clone(), (def, value));
                }
            }
        }
        let scope = Arc::new(scope);
        self.scopes.insert(key, scope.clone());
        Some(scope)
    }

    /// The value of a declaration at a node whose subtree sets `scope`,
    /// where it uses one of those tokens (D-1636-1); `None` where it uses
    /// none, or its value there does not fit its property, which leaves
    /// the value it has everywhere else.
    fn at_scope(
        &mut self,
        decl: &Decl,
        order: Option<u32>,
        scope: &Arc<TokenScope>,
    ) -> Option<DeclValue> {
        if decl.span.is_detached() {
            return None;
        }
        let at = use_key(decl.span, order);
        let found = self
            .cascade
            .token_uses
            .get(&at)
            .cloned()
            .or_else(|| self.compiler.token_uses.borrow().get(&at).cloned())?;
        let uses = match self.token_uses.get(&at) {
            Some(uses) => uses.clone(),
            None => {
                let values = Values::new(self.compiler.values, found.file.clone());
                let uses = Arc::new(self.compiler.values.tokens.uses_in(
                    &values,
                    &found.node,
                    &found.file,
                ));
                self.token_uses.insert(at, uses.clone());
                uses
            }
        };
        if !scope.keys().any(|name| uses.contains(name)) {
            return None;
        }
        let key = (at, scope.clone());
        if let Some(value) = self.scoped_values.get(&key) {
            return value.clone();
        }
        let values = Values::new(self.compiler.values, found.file.clone())
            .applying(found.applies)
            .in_scope(Some(scope.clone()))
            .quietly();
        // Compiled as the build compiles it, with every check of its
        // value, quietly, in the namespace of the sheet it is in.
        let compiler = self.compiler;
        let quiet = compiler.quiet.replace(true);
        let rule_order = compiler.rule_order.replace(order);
        let own = compiler.own.replace(
            compiler
                .host
                .and_then(|host| host.sheet_component(&found.file)),
        );
        let value = found.node.cast::<ast::Declaration<'_>>().and_then(|node| {
            compiler
                .declarations(&values, std::iter::once(node))
                .into_iter()
                .next()
                .map(|compiled| compiled.value)
        });
        compiler.own.replace(own);
        compiler.rule_order.set(rule_order);
        compiler.quiet.set(quiet);
        let value =
            value.filter(|value| matches!(value, DeclValue::Value(_) | DeclValue::Drawn(..)));
        self.scoped_values.insert(key, value.clone());
        value
    }

    /// Compiles a scoped rule, in document order, once: its errors are
    /// reported whether or not it applies to the build, its warnings that
    /// something has no effect yet only when it does, and the rules that
    /// apply are kept for the walk.
    fn compile_scoped(&mut self, node: &SyntaxNode) {
        let Some(rule) = node.cast::<ast::ScopedRule<'_>>() else {
            return;
        };
        let applies = rule.scopes().all(|scope| {
            let mut names = scope.names().map(|n| n.get().clone());
            match scope.kind() {
                "variant" => {
                    condition::scope_applies(self.switches(), self.variant.as_ref(), scope)
                }
                "target" => {
                    names.any(|n| self.target.is_some() && Target::from_name(&n) == self.target)
                }
                _ => false,
            }
        });
        // Values are evaluated in the file that holds the rule, which
        // function calls see as theirs.
        let file = self.build.file_of(self.db, node.span());
        let values = Values::new(self.compiler.values, file).applying(applies);
        self.order += 1;
        self.compiler.applies.set(applies);
        let compiled = self.compiler.compile_rule(
            &values,
            rule.selectors(),
            rule.declarations(),
            Origin::Local,
            self.order,
            rule.span(),
        );
        self.compiler.applies.set(true);
        self.marks |= compiled.rules.iter().any(|rule| {
            let subject = rule.selector.steps.last();
            matches!(subject.and_then(|(_, c)| c.name.as_ref()),
                Some(NodeName::Part(name)) if name.as_str() == MARKER_PART)
        });
        // A token is set for a subtree by a stylesheet's rule (D-1636-1).
        for token in rule.tokens() {
            diag::report(
                self.db,
                Diagnostic::error(
                    token.to_untyped().span(),
                    "a scoped rule in content cannot set a token",
                )
                .with_hint("set it in a stylesheet's rule, which content can match by a class"),
            );
        }
        if !applies {
            return;
        }
        self.compiler.lint_rule(&compiled);
        // A page is styled by the stylesheets' rules only (SPEC §5.4).
        if let Some(rule) = compiled
            .rules
            .iter()
            .chain(compiled.steps.iter().map(|s| &s.rule))
            .find(|r| r.selector.subject().name == Some(NodeName::Page))
        {
            diag::report(
                self.db,
                Diagnostic::warning(
                    rule.selector_span,
                    "a scoped rule in content does not style pages, so this rule has no effect on them",
                )
                .with_hint("set page properties in a stylesheet's `page { .. }` rule"),
            );
        }
        for literal in literal_colours(rule) {
            diag::report(
                self.db,
                Diagnostic::warning(
                    literal.span(),
                    eco_format!("a raw colour, `{}`, in a scoped rule", literal.full_text()),
                )
                .with_code(OVERRIDE_LITERAL)
                .with_hint(
                    "define a token for it in a stylesheet (`$warn: #d62728;`) and write `$warn` here",
                ),
            );
        }
        for rule in &compiled.rules {
            self.scoped_needs.add(&rule.selector);
        }
        self.step_rules.extend(compiled.steps);
        self.state_rules.extend(compiled.states);
        self.compiled.insert(node.span(), compiled.rules);
    }

    /// The component whose parsed default sheet holds `node`, a `trailer`
    /// declaration, with that sheet: its namespace and text. `None` for a
    /// declaration in a file of the project, or in a sheet compiled ahead
    /// of time, which has no text to name.
    fn component_sheet_of(
        &self,
        node: &SyntaxNode,
    ) -> Option<(Name, crate::component::ComponentText)> {
        let span = node.span();
        if span.id() != Some(FileId::DETACHED) {
            return None;
        }
        let project = self.build.project(self.db);
        let host = crate::db::component_host(self.db, project).as_ref()?;
        // Every detached source has the same id, and sheets alike number
        // alike: the sheet is the one whose tree holds this very node.
        host.stylesheets().find_map(|(component, sheet)| {
            let source = sheet.source.as_ref()?;
            let found = source.find(span)?;
            found.get().is_same(node).then(|| {
                (
                    component.manifest.namespace(),
                    crate::component::ComponentText::Sheet(
                        component.name().clone(),
                        source.clone(),
                    ),
                )
            })
        })
    }

    /// The language a style sets text in: its `lang`, or the manifest's
    /// language where that is `auto` or not a language tag, as the text
    /// stage reads it.
    fn language(&self, style: &ComputedStyle) -> Lang {
        let props = &self.cascade.properties;
        let tag = match style.value(props, builtin_id!("lang")) {
            Some(folio_component::Value::Str(tag)) => Lang::new(tag),
            _ => None,
        };
        tag.unwrap_or_else(|| self.default_lang.clone())
    }

    /// Places the blocks of a grid with `header_rows` header rows, whose
    /// computed style is `style`, as layout places them (SPEC §7.4), and
    /// records where each starts: as many columns as the grid's `column-tracks` give, or as its
    /// cells ask for. A `cell` takes its `colspan`, `rowspan`, `column` and
    /// `row`; any other block one column and row.
    fn place_cells(
        &mut self,
        children: &[Child<'_>],
        header_rows: usize,
        style: &ComputedStyle,
        context: Option<ContextKey<'a>>,
    ) {
        // The blocks the variant has, by its conditions, and whether each is
        // shown, as far as it can be told before they are styled: Select
        // leaves out those that compute `display: none`, told here by the
        // rules that do not depend on their places.
        let cells: Vec<(&Element, bool)> = children
            .iter()
            .enumerate()
            .filter_map(|(i, child)| match child {
                Child::Element(element) => Some((i, *element)),
                Child::Part(..) => None,
            })
            .filter(|&(_, element)| self.kept(element))
            .collect::<Vec<_>>()
            .into_iter()
            .map(|(i, element)| {
                let hidden = self.hidden(children, i, style, context);
                if hidden {
                    self.probe_hidden.insert(element.location);
                }
                (element, !hidden)
            })
            .collect();
        let given = column_count(style, &self.cascade.properties);
        let specs: Vec<(CellSpec, bool)> = cells
            .iter()
            .map(|&(element, shown)| (cell_spec(element), shown))
            .collect();
        let header_rows = match specs.iter().all(|&(_, shown)| shown) {
            true => header_rows,
            false => super::grid::shown_headers(&specs, given, header_rows),
        };
        let shown: Vec<CellSpec> = (specs.iter())
            .filter(|(_, shown)| *shown)
            .map(|&(spec, _)| spec)
            .collect();
        let (places, _) = place(&shown, super::grid::columns(&shown, given));
        let headers = headers(&places, header_rows);
        let from_one = |n: usize| u32::try_from(n + 1).unwrap_or(u32::MAX);
        let shown = cells.iter().filter(|(_, shown)| *shown);
        for ((element, _), place) in shown.zip(places) {
            let cell = CellPlace {
                column: from_one(place.column),
                row: from_one(place.row),
                header: Some(place.row < headers),
            };
            if self.cell_places.insert(element.location, cell).is_none() {
                self.placed_in_order.push(element.location);
            }
        }
    }

    /// Whether the Select stage keeps an element as far as the variant
    /// conditions say: `#in-variant` of this variant, `#except-variant` of
    /// another (SPEC §6.2).
    fn kept(&self, element: &Element) -> bool {
        condition::shows(|| self.switches(), self.variant.as_ref(), element)
    }

    /// The value of each switch in the build's variant.
    fn switches(&self) -> &'a condition::Values {
        let project = self.build.project(self.db);
        condition::values(self.db, project, self.variant.clone())
    }

    /// Whether child `i` of a grid, whose style is `parent`, computes
    /// `display: none` by the rules that do not test its place.
    fn hidden(
        &mut self,
        children: &[Child<'_>],
        i: usize,
        parent: &ComputedStyle,
        context: Option<ContextKey<'a>>,
    ) -> bool {
        let Child::Element(element) = children[i] else {
            return false;
        };
        let view = self.view(children, i, Role::Subject, &self.cascade.needs);
        let key = MatchKey::new(self.db, self.build, view, context);
        let matched = match_node(self.db, key).clone();
        // The scoped rules of content that match it, its own among them,
        // as `node` applies them, so that a cell a scoped rule hides takes
        // no column (#787).
        let mark = self.scoped.len();
        for node in own_rules(element) {
            if let Some(rules) = self.compiled.get(&node.span()) {
                self.scoped.extend(rules.iter().cloned());
            }
        }
        let mut local = if self.scoped.is_empty() {
            EcoVec::new()
        } else {
            self.scoped_decls(&self.view(children, i, Role::Subject, &self.scoped_needs))
        };
        self.scoped.truncate(mark);
        // A probe: the element's own errors are reported where it is
        // styled, if the build keeps it.
        local.extend(self.inline(element, false));
        let style = self.compute(Some(parent), &matched, &local);
        self.displays_none(&style)
    }

    /// The declarations of the scoped rules of content in scope that match
    /// a node, whose view for them is `view`, in the order of their
    /// priority: the chain of the scoped views of its ancestors above it.
    /// `node`, `vector_node` and the probe of `place_cells` all match
    /// scoped rules so, and must agree (#787).
    fn scoped_decls(&self, view: &NodeView) -> EcoVec<Decl> {
        self.scoped_hits(view)
            .into_iter()
            .flat_map(|rule| rule.declarations.iter().cloned())
            .collect()
    }

    /// The scoped rules that match a node, lowest priority first.
    fn scoped_hits(&self, view: &NodeView) -> Vec<&Rule> {
        let mut chain: Vec<&NodeView> = vec![view];
        chain.extend(self.scoped_chain.iter().rev());
        let mut hits: Vec<&Rule> = self
            .scoped
            .iter()
            .filter(|r| r.selector.matches(&chain))
            .collect();
        hits.sort_by_key(|r| r.priority);
        hits
    }

    /// Whether a style computes `display: none`.
    fn displays_none(&self, style: &ComputedStyle) -> bool {
        template::displays_none(style, &self.cascade.properties)
    }

    /// The declarations an element makes for itself: its `override`
    /// fields and layout hints (SPEC §5.4), checked against their
    /// properties, lowest priority first. They rank by form, not by the
    /// order the fields are written in: hints, then scoped hints, then
    /// `override`, then scoped `override@…`; of two scopes, a target ranks
    /// above a variant, as the overlays of SPEC §5.1 do (D-592-1). Where
    /// the element does not `apply` to the build, an unknown token leaves
    /// its declaration out without a word, as in a rule of another variant
    /// (SPEC §5.4).
    fn inline(&self, element: &Element, applies: bool) -> Vec<Decl> {
        // One list per form, in rank order: [hint, hint@variant,
        // hint@target, override, override@variant, override@target, the
        // fields of `styled`].
        let mut ranked: [Vec<Decl>; 7] = Default::default();
        let styled = is_styled(&element.name);
        let written = std::cell::OnceCell::new();
        for (key, value) in element.fields.iter() {
            let (field, scope) = match key.split_once('@') {
                Some((field, scope)) => (field, Some(scope)),
                None => (key.as_str(), None),
            };
            if let Some(scope) = scope {
                let applies = self.variant.as_ref().is_some_and(|v| v.as_str() == scope)
                    || (self.target.is_some() && Target::from_name(scope) == self.target);
                if !applies {
                    continue;
                }
            }
            // 0 unscoped, 1 for the build's variant, 2 for its target. A
            // scope that names both is the variant's, as promotion reads it.
            let scoped = match scope {
                None => 0,
                Some(scope) if self.variant.as_ref().is_some_and(|v| v.as_str() == scope) => 1,
                Some(_) => 2,
            };
            // Problems are reported where the field, or the entry of a
            // dictionary literal, was written, else at the element. That
            // is read from the syntax only when there is one to report.
            let at = |entry: Option<&str>| {
                let written = written.get_or_init(|| self.written(element));
                let find = |entry| {
                    written
                        .iter()
                        .find(|w| w.key == *key && w.entry.as_deref() == entry)
                        .map(|w| w.span)
                };
                entry
                    .and_then(|entry| find(Some(entry)))
                    .or_else(|| find(None))
                    .unwrap_or(element.span)
            };
            if field == "override" {
                if let Value::Dict(dict) = value {
                    for (name, v) in dict.iter() {
                        let at = || at(Some(name));
                        if let Some(decl) = self.inline_decl(key, name, v, element, &at, applies) {
                            ranked[3 + scoped].push(decl);
                        }
                    }
                }
            } else if styled && is_style_field(field) {
                // Every property of `styled`, a hint's included, is its
                // own declaration, the strongest form.
                if let Some(decl) =
                    self.inline_decl(key, field, value, element, &|| at(None), applies)
                {
                    ranked[6].push(decl);
                }
            } else if LAYOUT_HINTS.contains(&field)
                && let Some(decl) =
                    self.inline_decl(key, field, value, element, &|| at(None), applies)
            {
                ranked[scoped].push(decl);
            }
        }
        ranked.into_iter().flatten().collect()
    }

    /// Where the call that made `element` wrote its named fields, and the
    /// entries of a dictionary literal given as one ([`calls_in`]).
    fn written(&self, element: &Element) -> EcoVec<Written> {
        let Some(id) = element.span.id() else {
            return EcoVec::new();
        };
        let project = self.build.project(self.db);
        // The call that made it, if it is a call of the element itself:
        // not an element markup made, nor one a function made under
        // another name.
        source_with_id(self.db, project, id)
            .and_then(|file| {
                calls_in(self.db, file)
                    .iter()
                    .find(|call| {
                        call.span == element.span && call.callee == element.name.name.as_str()
                    })
                    .map(|call| call.fields.clone())
            })
            .unwrap_or_default()
    }

    /// A declaration of the field `key`: `override` or a hint, with the
    /// warning a stylesheet's declaration would give if no stage reads its
    /// property yet. Its problems are reported at `at`: where the field or
    /// the entry was written, worked out only when there is one.
    fn inline_decl(
        &self,
        key: &str,
        name: &str,
        value: &Value,
        element: &Element,
        at: &dyn Fn() -> Span,
        applies: bool,
    ) -> Option<Decl> {
        let span = element.span;
        // Where the declaration was written, for messages, worked out only
        // when there is one: an entry of `override`, a field of `styled`,
        // or a hint, whose field is the property and so is not named twice
        // (#550). A scoped key keeps its scope: `override@exam`, or `for
        // `@exam`` after a hint or a field of `styled`.
        let place = || -> EcoString {
            let (field, scope) = match key.split_once('@') {
                Some((field, scope)) => (field, Some(scope)),
                None => (key, None),
            };
            let scope = scope.map_or(EcoString::new(), |s| eco_format!(" for `@{s}`"));
            if field == "override" {
                eco_format!(" in `{key}`")
            } else if is_styled(&element.name) {
                eco_format!(" in `styled`{scope}")
            } else {
                scope
            }
        };
        let prop = self.compiler.property_named(name, at)?;
        let property = self.cascade.properties.get(prop);
        let declared = self.resolve_tokens(value, span, at, applies)?;
        if holds_colour(value) {
            diag::report(
                self.db,
                Diagnostic::warning(
                    at(),
                    eco_format!("a raw colour for `{}`{}", property.name, place()),
                )
                .with_code(OVERRIDE_LITERAL)
                .with_hint(
                    "define a token for it in a stylesheet (`$warn: #d62728;`) and name it here as `tok.warn`",
                ),
            );
        }
        let computed = match check_property(&declared, property, true) {
            Ok(computed) => computed,
            Err(message) => {
                diag::report(
                    self.db,
                    Diagnostic::error(
                        at(),
                        eco_format!("wrong value for `{}`{}: {message}", property.name, place()),
                    ),
                );
                return None;
            }
        };
        if let Some(message) = super::value::warning(property, &computed) {
            diag::report(self.db, Diagnostic::warning(at(), message));
        }
        if property.name.namespace.is_none()
            && property.name.name.as_str() == "show-only"
            && let Some((message, hint)) = self.compiler.check_show_only(&declared)
        {
            let mut diagnostic = Diagnostic::error(
                at(),
                eco_format!("wrong value for `show-only`{}: {message}", place()),
            );
            if let Some(hint) = hint {
                diagnostic = diagnostic.with_hint(hint);
            }
            diag::report(self.db, diagnostic);
            return None;
        }
        // Reported only where the element is in the build (SPEC §7.9).
        if applies
            && !self
                .compiler
                .lint_inapplicable_to(property, &declared, element, at)
        {
            self.compiler
                .lint_not_implemented(property, Some(&declared), true, at);
        }
        Some(Decl {
            prop,
            value: DeclValue::Value(declared),
            span,
        })
    }

    /// The declared value of a field's value, with its token references
    /// (`tok.warn`, SPEC §5.4) resolved against the build's tokens: as the
    /// whole value, or as items of a list. `None` after an error, such as
    /// an unknown token, which is reported at `at` where the element
    /// `applies` to the build and left unreported where it does not.
    /// `span`, the element's, names the file whose tokens apply.
    fn resolve_tokens(
        &self,
        value: &Value,
        span: Span,
        at: &dyn Fn() -> Span,
        applies: bool,
    ) -> Option<Declared> {
        if !holds_token(value) {
            return Some(Declared::Value(value.clone()));
        }
        let values =
            Values::new(self.compiler.values, self.build.file_of(self.db, span)).applying(applies);
        resolve_tokens(&values, value, span, at)
    }

    /// The view of child `i` of `siblings` in a role, as a set of rules
    /// needs to see it: its previous siblings are seen in the rules'
    /// context, and each node's fields as the attribute tests for its name
    /// name them.
    ///
    /// Positions and previous siblings count the elements of the body
    /// only (SPEC §5.1): a part has no position and no previous siblings,
    /// and the elements around it skip it. Script numbers count among
    /// themselves, and the other elements skip them (D-648-1).
    fn view(&self, siblings: &[Child<'_>], i: usize, role: Role, needs: &Needs) -> NodeView {
        if let Some((key, subject, context)) = &self.fixed
            && i == 0
            && std::ptr::eq(needs, &self.cascade.needs)
            && siblings_key(siblings) == *key
        {
            return match role {
                Role::Subject => subject.clone(),
                Role::Context => context.clone(),
            };
        }
        self.view_with(siblings, i, role, needs, true, false)
    }

    /// The rank of child `i` of `siblings`, counted from 1, among the
    /// children of the body that selectors count with it: the elements
    /// other than script numbers and dates, the script numbers, or the
    /// script dates (D-648-1, #716). The ranks of a list the walk holds are
    /// counted once and kept while it holds it; any other list is counted
    /// each time.
    fn rank(&self, siblings: &[Child<'_>], i: usize) -> u32 {
        let count = || -> Arc<[u32]> {
            let mut counts = [0u32; 4];
            siblings
                .iter()
                .map(|&child| {
                    let count = &mut counts[usize::from(self.kind(child))];
                    if matches!(child, Child::Element(_)) {
                        *count = count.saturating_add(1);
                    }
                    *count
                })
                .collect()
        };
        let key = siblings_key(siblings);
        let mut held = self.ranks.borrow_mut();
        let ranks = match held.iter_mut().rev().find(|(held, _)| *held == key) {
            Some((_, ranks)) => ranks.get_or_insert_with(count).clone(),
            // A list the walk does not hold, such as the one child of the
            // root, is counted each time.
            None => count(),
        };
        ranks[i]
    }

    /// What a child counts among for positions and previous siblings
    /// ([`kind_of`]); what a generator drew counts among itself alone, so
    /// that the children written in its instance keep the places they had
    /// when the generator read their styles (SPEC §3.2).
    fn kind(&self, child: Child<'_>) -> u8 {
        match child {
            Child::Element(element) if self.drawn.contains(&element.location) => 3,
            _ => kind_of(child),
        }
    }

    /// [`view`](Self::view), with previous siblings only if `prev`: those
    /// of a previous sibling are not seen. With `blind`, the node is seen
    /// without its place, as the probe of `place_cells` saw it.
    fn view_with(
        &self,
        siblings: &[Child<'_>],
        i: usize,
        role: Role,
        needs: &Needs,
        prev: bool,
        blind: bool,
    ) -> NodeView {
        let name = name_of(siblings[i]);
        let own = needs.of(&name);
        let need = own.need(role);
        let body = body_range(siblings);
        let (full, prev) = if body.contains(&i) {
            let cell = match siblings[i] {
                Child::Element(element) if !blind => {
                    self.cell_places.get(&element.location).copied()
                }
                _ => None,
            };
            // A block the probe hid sees its previous siblings as the
            // probe did, without their places.
            let blind = matches!(siblings[i], Child::Element(element)
                if self.probe_hidden.contains(&element.location));
            // Positions and previous siblings skip the numbers a script
            // shows, as they skip text, and a number counts among the
            // numbers beside it (D-648-1). First and last step past the
            // neighbours of the other kind; the index comes from ranks
            // counted once per list of siblings.
            let kind = self.kind(siblings[i]);
            let counted = |j: &usize| self.kind(siblings[*j]) == kind;
            let full = Position {
                first: need.first && !(body.start..i).any(|j| counted(&j)),
                last: need.last && !(i + 1..body.end).any(|j| counted(&j)),
                index: if need.index {
                    self.rank(siblings, i)
                } else {
                    0
                },
                cell: cell.map(|cell| need.place(cell)).unwrap_or_default(),
                ..Position::default()
            };
            let count = if prev { need.prev } else { 0 };
            let prev = (body.start..i)
                .rev()
                .filter(counted)
                .take(count)
                .map(|j| self.view_with(siblings, j, Role::Context, needs, false, blind))
                .collect();
            (full, prev)
        } else {
            (Position::default(), EcoVec::new())
        };
        let children = if need.children {
            // A generated instance's children as written (SPEC §3.2).
            let own = match siblings[i] {
                Child::Element(element) => match self.originals.get(&element.location) {
                    Some(original) => Child::Element(original),
                    None => siblings[i],
                },
                part => part,
            };
            own.children()
                .iter()
                .filter(|&&c| !is_transparent(c))
                .map(|&c| {
                    let name = name_of(c);
                    let fields = &needs.of(&name).fields;
                    subject(c, name, fields)
                })
                .collect()
        } else {
            EcoVec::new()
        };
        NodeView {
            pos: need.position(full),
            prev,
            children,
            subject: subject(siblings[i], name, &own.fields),
        }
    }
}

impl<'a> Restyle for Walker<'a> {
    type Cx = Option<ContextKey<'a>>;

    fn restyle(
        &mut self,
        name: NodeName,
        cx: Self::Cx,
        parent: &ComputedStyle,
        extra: EcoVec<Decl>,
    ) -> (ComputedStyle, Self::Cx) {
        self.restyle_classed(name, EcoVec::new(), cx, parent, extra)
    }

    fn restyle_classed(
        &mut self,
        name: NodeName,
        classes: EcoVec<EcoString>,
        cx: Self::Cx,
        parent: &ComputedStyle,
        extra: EcoVec<Decl>,
    ) -> (ComputedStyle, Self::Cx) {
        let view = NodeView {
            subject: Subject {
                name,
                classes,
                label: None,
                fields: EcoVec::new(),
            },
            pos: Position::default(),
            prev: EcoVec::new(),
            children: EcoVec::new(),
        };
        let key = MatchKey::new(self.db, self.build, view.clone(), cx);
        let mut matched = match_node(self.db, key).clone();
        if self.in_furniture {
            matched.retain(|&mut r| {
                super::rules::is_furniture_graphic(&self.cascade.rules[r as usize].selector.steps)
            });
        }
        let style = self.compute(Some(parent), &matched, &extra);
        (style, Some(ContextKey::new(self.db, view, cx)))
    }

    fn restyle_cell(
        &mut self,
        cx: Self::Cx,
        parent: &ComputedStyle,
        place: CellPlace,
        prev: &[CellPlace],
    ) -> (ComputedStyle, Self::Cx) {
        let name = NodeName::Element(QualifiedName::unqualified(
            Name::new("cell").expect("an identifier"),
        ));
        // The place is in the view of each role whose rules need it, as
        // the subject (`cell:nth-col(2)`) or as the context of what the cell
        // holds (`cell:nth-col(2) > strong`), so the memoised matches are
        // keyed by it only there (#429, #537). The cells before it are
        // its previous siblings, as many as `+` chains look at, each seen
        // as a context with its place (`cell:nth-col(1) + cell`, #539).
        let needs = self.cascade.needs.of(&name);
        let cell = |role: Role, place: CellPlace, prev: EcoVec<NodeView>| NodeView {
            subject: Subject {
                name: name.clone(),
                classes: EcoVec::new(),
                label: None,
                fields: EcoVec::new(),
            },
            pos: Position {
                cell: needs.need(role).place(place),
                ..Position::default()
            },
            prev,
            children: EcoVec::new(),
        };
        let view = |role: Role| {
            let before = prev
                .iter()
                .rev()
                .take(needs.need(role).prev)
                .map(|&place| cell(Role::Context, place, EcoVec::new()))
                .collect();
            cell(role, place, before)
        };
        let key = MatchKey::new(self.db, self.build, view(Role::Subject), cx);
        let matched = match_node(self.db, key).clone();
        let style = self.compute(Some(parent), &matched, &EcoVec::new());
        (
            style,
            Some(ContextKey::new(self.db, view(Role::Context), cx)),
        )
    }

    fn plain(&mut self, parent: &ComputedStyle, extra: EcoVec<Decl>) -> ComputedStyle {
        self.compute(Some(parent), &EcoVec::new(), &extra)
    }

    fn term(&mut self, element: &QualifiedName, style: &ComputedStyle) -> Option<EcoString> {
        let project = self.build.project(self.db);
        crate::model::term(self.db, project, element, &self.language(style))
    }

    fn word(
        &mut self,
        element: &QualifiedName,
        key: &Name,
        style: &ComputedStyle,
    ) -> Option<EcoString> {
        let lang = self.language(style);
        let project = self.build.project(self.db);
        // The word of the element's component in the language, else the
        // core's (SPEC §4.5, D-479-1).
        let word = match &element.namespace {
            Some(_) => {
                let host = crate::db::component_host(self.db, project).as_ref()?;
                let component = host.element(element).ok()?.component;
                crate::locale::component_word(component, &lang, key.as_str())
                    .or_else(|| crate::locale::word(&lang, key.as_str()))?
            }
            None => crate::locale::word(&lang, key.as_str())?,
        };
        Some(word.text.into())
    }

    fn props(&self) -> &Properties {
        &self.cascade.properties
    }
}

/// The number of tracks the computed `column-tracks` of a grid gives,
/// `repeat(..)` counted out, or 0 when it gives none: the columns its cells
/// flow across, for `:nth-col` (SPEC §7.4). Only the number of tracks
/// matters, not their sizes.
pub(crate) fn column_count(style: &ComputedStyle, props: &Properties) -> usize {
    style
        .value(props, builtin_id!("column-tracks"))
        .and_then(|v| {
            parse_tracks(
                v,
                folio_component::Abs::pt(10.0),
                folio_component::Abs::zero(),
            )
        })
        .map_or(0, |tracks| tracks.len())
}

/// The parts of an element that the variant removes, which its template
/// reads as unset, and those it shows as a space with their blocks kept,
/// which its template places but its conditions read as unset (see
/// `template::Fields`). Removed: those with `display: none`, those
/// `show-only` does not keep (SPEC §6.2), and those shown as `hidden` or
/// `space` of an element that keeps no block for them (§6.3).
fn hidden_parts(
    props: &Properties,
    style: &ComputedStyle,
    children: &[StyledNode],
    element: &Element,
) -> (Vec<Name>, Vec<Name>) {
    use folio_component::Value as V;
    let display = builtin_id!("display");
    let kept: Option<Vec<EcoString>> = match style.value(props, builtin_id!("show-only")) {
        None | Some(V::None) => None,
        Some(V::Array(items)) => Some(items.iter().filter_map(word).collect()),
        Some(other) => Some(word(other).into_iter().collect()),
    };
    // Only a block keeps the block of a part shown as `hidden` or
    // `space`; elsewhere Select leaves the part out.
    let block = is_block(element);
    let mut removed = Vec::new();
    let mut spaces = Vec::new();
    for child in children {
        let NodeName::Part(name) = &child.name else {
            continue;
        };
        // `show-only` keeps the children it names and, condensed, those
        // that hold one.
        if kept
            .as_ref()
            .is_some_and(|kept| !holds_kept(name, child, kept))
        {
            removed.push(name.clone());
            continue;
        }
        match child.style.value(props, display) {
            Some(V::None) => removed.push(name.clone()),
            Some(V::Keyword(k)) if matches!(k.as_str(), "hidden" | "space") => {
                if block {
                    spaces.push(name.clone());
                } else {
                    removed.push(name.clone());
                }
            }
            _ => {}
        }
    }
    (removed, spaces)
}

/// Whether a part is named in `kept`, or holds a node that is.
fn holds_kept(name: &Name, part: &StyledNode, kept: &[EcoString]) -> bool {
    fn named(node: &StyledNode, kept: &[EcoString]) -> bool {
        let found = match &node.name {
            // By its name, or qualified with its component's namespace
            // (`exam.answer`), as Select matches it.
            NodeName::Element(e) => kept
                .iter()
                .any(|k| k == e.name.as_str() || *k == e.to_string()),
            NodeName::Part(p) => kept.iter().any(|k| k == p.as_str()),
            NodeName::Page => return false,
        };
        found || node.children.iter().any(|c| named(c, kept))
    }
    kept.iter().any(|k| k == name.as_str()) || part.children.iter().any(|c| named(c, kept))
}

/// A name as a list of names holds it: a keyword or a string.
fn word(value: &folio_component::Value) -> Option<EcoString> {
    match value {
        folio_component::Value::Keyword(k) => Some(k.as_str().into()),
        folio_component::Value::Str(s) => Some(s.clone()),
        _ => None,
    }
}

/// Whether a value of content is a colour written as a literal, such as
/// `rgb("d62728")`, rather than a token reference, or a list with one as
/// an item: the lint `override-literal` (SPEC §5.4). Like
/// [`holds_token`], it looks one level deep only.
fn holds_colour(value: &Value) -> bool {
    match value {
        Value::Color(_) => true,
        Value::Array(items) => items.iter().any(|v| matches!(v, Value::Color(_))),
        _ => false,
    }
}

/// Whether any field of an element names a token: in its `override`, a
/// hint or a field of `styled`. It may name one in another field too.
fn names_tokens(element: &Element) -> bool {
    element.fields.iter().any(|(_, value)| match value {
        Value::Dict(dict) => dict.iter().any(|(_, v)| holds_token(v)),
        value => holds_token(value),
    })
}

/// Whether a value is a token reference or a list with one as an item. It
/// looks one level deep only: values can share parts, and a walk of all of
/// them could take exponential time.
fn holds_token(value: &Value) -> bool {
    match value {
        Value::Token(_) => true,
        Value::Array(items) => items.iter().any(|v| matches!(v, Value::Token(_))),
        _ => false,
    }
}

/// A value with its token references resolved; see
/// [`Walker::resolve_tokens`].
fn resolve_tokens(
    values: &Values<'_>,
    value: &Value,
    span: Span,
    at: &dyn Fn() -> Span,
) -> Option<Declared> {
    match value {
        Value::Token(name) => values.token(name, span, at),
        Value::Array(items) if holds_token(value) => items
            .iter()
            .map(|item| match item {
                Value::Token(name) => values.token(name, span, at),
                _ => Some(Declared::Value(item.clone())),
            })
            .collect::<Option<EcoVec<_>>>()
            .map(Declared::List),
        _ => Some(Declared::Value(value.clone())),
    }
}

/// Whether two language tags name one language: the same primary subtag,
/// and the same script where both write one, whatever their regions. So
/// `en-GB` and `en` are one, `sr` and `sr-Cyrl` too, but `sr-Latn` and
/// `sr-Cyrl` two (SPEC §7.8).
fn same_language(a: &Lang, b: &Lang) -> bool {
    // The script is the subtag of four letters after the primary one,
    // before any singleton (`x-…` and extensions), whose subtags are not
    // scripts. `Lang::new` checked the form.
    fn script(lang: &Lang) -> Option<&str> {
        lang.as_str()
            .split('-')
            .skip(1)
            .take_while(|subtag| subtag.len() > 1)
            .find(|subtag| subtag.len() == 4 && subtag.bytes().all(|b| b.is_ascii_alphabetic()))
    }
    a.primary() == b.primary()
        && match (script(a), script(b)) {
            (Some(x), Some(y)) => x == y,
            _ => true,
        }
}

/// Whether an element is the `doc` element, whose sections are styled by
/// queries of their own ([`styled_block`]).
fn is_doc(element: &Element) -> bool {
    element.name.namespace.is_none() && element.name.name.as_str() == "doc"
}

/// Whether an element is a section.
fn is_section(element: &Element) -> bool {
    element.name.namespace.is_none() && element.name.name.as_str() == "section"
}

/// Whether an element is a built-in `footnote`.
fn is_footnote(element: &Element) -> bool {
    element.name.namespace.is_none() && element.name.name.as_str() == "footnote"
}

/// Whether an element is a `math` element whose formula holds a vector.
fn holds_vector(element: &Element) -> bool {
    element.name.namespace.is_none()
        && element.name.name.as_str() == "math"
        && matches!(element.field("tree"), Some(Value::Math(formula)) if formula.has_vector())
}

/// The key of a list of siblings ([`siblings_key`]).
type SiblingsKey = (usize, usize);

/// A list of siblings the walker holds, with its ranks once counted.
type HeldRanks = (SiblingsKey, Option<Arc<[u32]>>);

/// A key for a list of siblings: the address and length of its storage.
/// Two lists alive at once have different keys unless they are the same
/// list, so the walker keeps counts under it only while it holds the list
/// ([`Walker::rank`]).
fn siblings_key(siblings: &[Child<'_>]) -> SiblingsKey {
    (siblings.as_ptr() as usize, siblings.len())
}

/// Whether selectors see past a child as they see past text: a number or a
/// date a script shows in markup (`script-number`, `script-date`, SPEC
/// §4.4, D-648-1, #716). It is
/// still styled by rules that name it, but it is no other element's
/// sibling or child for `+`, `:first`, `:last`, `:nth(n)` or `:has(..)`;
/// numbers count among the numbers beside them.
fn is_transparent(child: Child<'_>) -> bool {
    matches!(child, Child::Element(element) if crate::eval::is_script_value(element))
}

/// What selectors count a child among: `0` for other children, `1` for the
/// numbers a script shows and `2` for its dates, each counting only among
/// its own kind ([`is_transparent`]).
fn kind_of(child: Child<'_>) -> u8 {
    match child {
        Child::Element(element) if crate::eval::is_script_value(element) => {
            if element.name.name.as_str() == crate::eval::SCRIPT_NUMBER {
                1
            } else {
                2
            }
        }
        _ => 0,
    }
}

/// The range of `siblings` that the body's elements take. They are
/// contiguous, since the body is one field; the parts before and after
/// them are few, so this costs as many steps as there are parts.
fn body_range(siblings: &[Child<'_>]) -> std::ops::Range<usize> {
    let is_element = |c: &Child<'_>| matches!(c, Child::Element(_));
    match siblings.iter().position(is_element) {
        Some(start) => {
            start
                ..siblings
                    .iter()
                    .rposition(is_element)
                    .map_or(start, |e| e + 1)
        }
        None => 0..0,
    }
}

fn name_of(child: Child<'_>) -> NodeName {
    match child {
        Child::Element(element) => NodeName::Element(element.name.clone()),
        Child::Part(name, _) => {
            NodeName::Part(Name::new(name).expect("parts are named by identifiers"))
        }
    }
}

/// What selectors see of a node itself, whose name is `name`.
fn subject(child: Child<'_>, name: NodeName, fields: &BTreeSet<EcoString>) -> Subject {
    let Child::Element(element) = child else {
        return Subject {
            name,
            classes: EcoVec::new(),
            label: None,
            fields: EcoVec::new(),
        };
    };
    let classes = match element.field("class") {
        Some(Value::Array(items)) => items
            .iter()
            .filter_map(|v| match v {
                Value::Str(s) => Some(s.clone()),
                _ => None,
            })
            .collect(),
        _ => EcoVec::new(),
    };
    Subject {
        name,
        classes,
        label: element.label.clone(),
        fields: fields
            .iter()
            .filter_map(|f| Some((f.clone(), Attr::of(element.field(f)?)?)))
            .collect(),
    }
}

/// Every node of a styled tree that styles an element, by location: the
/// first, where an element has several.
fn collect_nodes<'a>(node: &'a StyledNode, out: &mut HashMap<Location, &'a StyledNode>) {
    if matches!(node.name, NodeName::Element(_)) {
        out.entry(node.location).or_insert(node);
    }
    for child in &node.children {
        collect_nodes(child, out);
    }
}

/// Whether a style's `presentation` makes a deck of the build: that of
/// the `doc` element of a build whose slides make a deck (SPEC §11.3,
/// D-1014-6), `deck`, or `auto` where the build may be one (D-1314-1,
/// [`crate::pipeline::slides::auto_deck`]). The deck of a handout
/// ([`Build::deck`]) is styled as a deck whatever it says.
fn is_deck(db: &dyn Db, build: Build<'_>, style: &ComputedStyle, props: &Properties) -> bool {
    match style.value(props, builtin_id!("presentation")) {
        Some(folio_component::Value::Keyword(k)) if k.as_str() == "deck" => true,
        Some(folio_component::Value::Keyword(k)) if k.as_str() == "handout" => false,
        _ => *crate::pipeline::slides::auto_deck(db, build),
    }
}

/// The slide master a style names by `slide-master` (SPEC §11.3), if it
/// names one.
fn slide_master<'s>(style: &'s ComputedStyle, props: &Properties) -> Option<&'s str> {
    match style.value(props, builtin_id!("slide-master")) {
        Some(folio_component::Value::Str(name)) => Some(name.as_str()),
        _ => None,
    }
}

/// Whether a style's `slide-role` is `title` (SPEC §11.3).
fn is_slide_title(style: &ComputedStyle, props: &Properties) -> bool {
    matches!(
        style.value(props, builtin_id!("slide-role")),
        Some(folio_component::Value::Keyword(k)) if k.as_str() == "title"
    )
}

/// Whether an element is the built-in one of a name.
fn is_builtin(element: &Element, name: &str) -> bool {
    element.name.namespace.is_none() && element.name.name.as_str() == name
}

/// What a block of a grid asks for its place: a `cell` its `colspan`,
/// `rowspan`, `column` and `row`; any other block one column and row.
pub(crate) fn cell_spec(element: &Element) -> CellSpec {
    let int = |field: &str| match element.field(field) {
        Some(Value::Int(n)) if is_builtin(element, "cell") => {
            usize::try_from((*n).clamp(1, MAX_TRACKS as i64)).ok()
        }
        _ => None,
    };
    CellSpec {
        colspan: int("colspan").unwrap_or(1),
        rowspan: int("rowspan").unwrap_or(1),
        column: int("column"),
        row: int("row"),
    }
}

/// Whether an element is a grid, whose blocks have places.
fn is_grid(element: &Element) -> bool {
    is_builtin(element, "grid")
}

/// The content file whose syntax tree has the id `id`. Its result stays
/// the same while the file does, so the queries that read it are cut off
/// when only text changes.
#[salsa::tracked(returns(copy))]
fn source_with_id(db: &dyn Db, project: crate::db::Project, id: FileId) -> Option<SourceFile> {
    project
        .sources(db)
        .values()
        .copied()
        .find(|file| file.source(db).id() == id)
}

/// Where each call in `file` that names a field wrote its named fields,
/// and the entries of a dictionary literal given as one, read from its
/// syntax: instances do not keep the spans of their arguments. Each call
/// is listed by its span, with the name it calls: `figure`, or `question`
/// for `exam.question`. Spans are numbers in the syntax tree, so an edit
/// elsewhere gives an equal result and styling is not re-run for it. Read
/// only when a field has a problem to report.
///
/// A field the call does not name itself, as one a spread gives, is not
/// listed, nor is an entry that a later spread or computed key may
/// replace.
#[salsa::tracked(returns(ref))]
fn calls_in(db: &dyn Db, file: SourceFile) -> EcoVec<Call> {
    let mut calls = EcoVec::new();
    // Every node, with an explicit stack: the tree may be deep.
    let mut stack = vec![file.source(db).root()];
    while let Some(node) = stack.pop() {
        stack.extend(node.children().rev());
        let Some(call) = node.cast::<ast::FuncCall<'_>>() else {
            continue;
        };
        let callee = match call.callee() {
            ast::Expr::Ident(ident) => ident.get().clone(),
            ast::Expr::FieldAccess(access) => access.field().get().clone(),
            _ => continue,
        };
        let fields = written(call);
        if !fields.is_empty() {
            calls.push(Call {
                span: node.span(),
                callee,
                fields,
            });
        }
    }
    calls
}

/// The named fields of a call, and the entries of a dictionary literal
/// given as one, with where each was written ([`calls_in`]).
fn written(call: ast::FuncCall<'_>) -> EcoVec<Written> {
    let mut out = EcoVec::new();
    for arg in call.args().items() {
        let ast::Arg::Named(named) = arg else {
            continue;
        };
        let key: EcoString = match named.scope() {
            Some(scope) => eco_format!("{}@{}", named.name().get(), scope.get()),
            None => named.name().get().clone(),
        };
        if let ast::Expr::Dict(dict) = named.expr() {
            let start = out.len();
            for item in dict.items() {
                let (entry, entry_span) = match item {
                    ast::DictItem::Named(pair) => (pair.name().get().clone(), pair.span()),
                    ast::DictItem::Keyed(pair) => match pair.key() {
                        ast::Expr::Str(text) => (text.get(), pair.span()),
                        // Its key is not known here, as a spread's are not:
                        // it may replace the entries before it.
                        _ => {
                            out.truncate(start);
                            continue;
                        }
                    },
                    ast::DictItem::Spread(_) => {
                        out.truncate(start);
                        continue;
                    }
                };
                out.push(Written {
                    key: key.clone(),
                    entry: Some(entry),
                    span: entry_span,
                });
            }
        }
        out.push(Written {
            key,
            entry: None,
            span: named.span(),
        });
    }
    out
}

/// The styles of the page masters of a build's slides (SPEC §7.1,
/// §11.3): for each slide master of [`SlideSheet::masters`] (or the
/// default one where the stylesheets define none) and each layout of
/// [`SlideSheet::layouts`], and for slides without one, the masters
/// [`master_name`] names, each on the first page or another, on the left
/// and the right. A slide's page is the `slide-size` of the deck's slide
/// master ([`SlideSheet::deck_master`]), and its body the smallest
/// rectangle that holds the layout's areas ([`SlideLayout::content`]);
/// without a layout, the slide less 5% of its width and height at each
/// edge, or the margins the slide master's declarations set. The slide
/// master's page properties apply, over the rules of the default master's
/// pages, and its `background` fills its pages; headers and footers are
/// the default master's, but where the slide master, or the deck's, has a
/// `footer` ([`Walker::slide_footer`]).
///
/// [`SlideLayout::content`]: crate::pipeline::slides::SlideLayout::content
/// [`SlideSheet::masters`]: crate::pipeline::slides::SlideSheet::masters
/// [`SlideSheet::layouts`]: crate::pipeline::slides::SlideSheet::layouts
/// [`SlideSheet::deck_master`]: crate::pipeline::slides::SlideSheet::deck_master
#[salsa::tracked(returns(ref))]
pub fn slide_masters(db: &dyn Db, build: Build<'_>) -> EcoVec<MasterStyle> {
    let Some(styled) = styles(db, build).as_ref() else {
        return EcoVec::new();
    };
    let project = build.project(db);
    let cascade = cascade(db, build);
    let tokens = cascade.tokens();
    let compiler = Compiler::for_cascade(db, project, cascade, &tokens);
    let mut walker = Walker::new(db, build, cascade, &compiler, false, false);
    // A slide's page takes `rem` lengths at the deck's font size, its
    // master's body's (D-1635-1).
    walker.styler.set_root(Some(styled.root.style.root_size()));
    let sheet = &cascade.slides;
    let deck = sheet.deck_master(styled.value(&styled.root, "slide-master"));
    let size = deck.map_or(DEFAULT_SLIDE_SIZE, |i| sheet.masters[i].size);
    let length =
        |abs: folio_component::Abs| Declared::Value(Value::Length(crate::eval::Length::abs(abs)));
    let inset = folio_component::Rect::new(
        folio_component::Point::new(size.width * DEFAULT_INSET, size.height * DEFAULT_INSET),
        folio_component::Size::new(
            size.width * (1.0 - 2.0 * DEFAULT_INSET),
            size.height * (1.0 - 2.0 * DEFAULT_INSET),
        ),
    );
    // Above the footer, where the master shows one (D-2227-2).
    let footed = |m: Option<usize>| {
        let own = m.and_then(|i| sheet.masters[i].prints_footer());
        let of_deck = || deck.and_then(|i| sheet.masters[i].prints_footer());
        own.or_else(of_deck).unwrap_or(false)
    };
    let masters: Vec<Option<usize>> = if sheet.masters.is_empty() {
        vec![None]
    } else {
        (0..sheet.masters.len()).map(Some).collect()
    };
    let mut out = EcoVec::new();
    for m in masters {
        let master = m.map(|m| &sheet.masters[m]);
        let span = master.map_or(Span::detached(), |m| m.span);
        let decl = |name: &str, value: Declared| Decl {
            prop: super::builtin_id_of(name),
            value: DeclValue::Value(value),
            span,
        };
        let margins = |body: folio_component::Rect| {
            [
                ("margin-top", body.origin.y),
                (
                    "margin-bottom",
                    size.height - body.origin.y - body.size.height,
                ),
                ("margin-inner", body.origin.x),
                ("margin-outer", size.width - body.origin.x - body.size.width),
            ]
            .into_iter()
            .map(|(name, abs)| decl(name, length(abs.max(folio_component::Abs::zero()))))
            .collect::<Vec<_>>()
        };
        let background = master.and_then(|m| m.background());
        let layouts = std::iter::once(None).chain(sheet.layouts.iter().enumerate().map(Some));
        for layout in layouts {
            // The default inset, the master's own declarations, then the
            // layout's areas: a later declaration wins.
            let mut decls: EcoVec<Decl> = EcoVec::new();
            decls.push(decl(
                "page-size",
                Declared::List(EcoVec::from([length(size.width), length(size.height)])),
            ));
            decls.extend(margins(inset));
            if footed(m) {
                let foot = size.height * super::slide_footer::FOOTER_INSET;
                decls.push(decl("margin-bottom", length(foot)));
            }
            decls.extend(
                master
                    .into_iter()
                    .flat_map(|m| m.declarations.iter().cloned()),
            );
            decls.push(decl(
                "page-size",
                Declared::List(EcoVec::from([length(size.width), length(size.height)])),
            ));
            if let Some(body) = layout.and_then(|(_, l)| l.content(size)) {
                decls.extend(margins(body));
            }
            let body_area = layout.and_then(|(_, l)| l.body_area(size));
            // A slide's layout is the same on every slide: decks are
            // one-sided, and a deck has as many pages as its slides,
            // unpadded.
            decls.push(decl(
                "sides",
                Declared::Keyword(Name::new("one").expect("an identifier")),
            ));
            decls.push(decl("page-count-multiple", Declared::Value(Value::Int(1))));
            for odd in [false, true] {
                let name = master_name(m, layout.map(|(i, _)| i), odd);
                for first in [false, true] {
                    for left in [false, true] {
                        let view = master_view(None, first, left);
                        let key = MatchKey::new(db, build, view.clone(), None);
                        let matched = match_node(db, key).clone();
                        let page = walker.compute(None, &matched, &decls);
                        let default = styled.master(None, first, left);
                        let context = Some(ContextKey::new(db, view, None));
                        let backdrop = walker.page_backdrop(
                            &page,
                            context,
                            &styled.root.style,
                            first,
                            left,
                            false,
                        );
                        let mut parts = default.parts.clone();
                        let own = walker.slide_footer(m, deck, &styled.root.style, &mut parts);
                        out.push(MasterStyle {
                            name: Some(name.clone()),
                            first,
                            left,
                            page,
                            header: default.header.clone(),
                            slide_footer: own.is_some().then_some(m).flatten(),
                            footer: own.unwrap_or_else(|| default.footer.clone()),
                            backdrop,
                            background,
                            body_area,
                            parts,
                        });
                    }
                }
            }
        }
    }
    walker.styler.finish();
    out
}

/// A page master of a slide made again from another ([`scoped_masters`]).
pub(crate) struct ScopedMaster<'a> {
    /// Its name.
    pub(crate) name: EcoString,
    /// The master it is made from.
    pub(crate) master: &'a MasterStyle,
    /// The tokens the slide sets, if any.
    pub(crate) scope: Option<Arc<TokenScope>>,
    /// The slide's outermost deck section, from 1, and the titles of the
    /// deck's, which its backdrop is told (D-1638-2).
    pub(crate) section: Option<usize>,
    pub(crate) sections: EcoVec<EcoString>,
}

/// The page masters `requests` name, each a copy of a master whose
/// header, footer, backdrop and furniture parts are styled again in the
/// tokens a slide sets for its subtree, under a name of its own
/// (D-1638-1): a slide's furniture is styled in the slide's scope, so
/// `slide.solo { $mode: $mode-solo; }` reaches its header and footer, and
/// its backdrop is told the slide's deck section (D-1638-2).
pub(crate) fn scoped_masters(
    db: &dyn Db,
    build: Build<'_>,
    styled: &Styled,
    requests: &[ScopedMaster<'_>],
) -> Vec<MasterStyle> {
    if requests.is_empty() {
        return Vec::new();
    }
    let project = build.project(db);
    let cascade = cascade(db, build);
    let tokens = cascade.tokens();
    let compiler = Compiler::for_cascade(db, project, cascade, &tokens);
    let mut walker = Walker::new(db, build, cascade, &compiler, false, false);
    walker.styler.set_root(Some(styled.root.style.root_size()));
    let mut out = Vec::with_capacity(requests.len());
    for request in requests {
        let master = request.master;
        let root = match &request.scope {
            Some(scope) => styled.root.style.with_scope(Some(scope.clone())),
            None => styled.root.style.clone(),
        };
        walker.backdrop_deck = (request.section, request.sections.clone());
        // A slide's pages take the default master's header and footer, or
        // its slide master's footer ([`slide_masters`]).
        let (header, mut footer, backdrop, mut parts) = walker.master_furniture(
            None,
            master.first,
            master.left,
            &master.page,
            &root,
            false,
            None,
        );
        if master.slide_footer.is_some() {
            let deck = (cascade.slides).deck_master(styled.value(&styled.root, "slide-master"));
            if let Some(own) = walker.slide_footer(master.slide_footer, deck, &root, &mut parts) {
                footer = own;
            }
        }
        out.push(MasterStyle {
            name: Some(request.name.clone()),
            header,
            footer,
            backdrop,
            parts,
            ..master.clone()
        });
    }
    walker.styler.finish();
    out
}

/// Changes the styles of nodes of a styled tree after the style stage, for
/// the Sequence stage (SPEC §2.1, §11.3).
pub(crate) struct Restyler<'a> {
    styler: Styler<'a>,
    /// The styles made, by the style changed and the master its blocks ask
    /// for.
    memo: HashMap<(ComputedStyle, EcoString), ComputedStyle>,
}

impl<'a> Restyler<'a> {
    /// A restyler of the styles of a styled tree.
    pub(crate) fn new(db: &'a dyn Db, styled: &'a Styled) -> Self {
        Self {
            styler: Styler::new_shared(&styled.properties, db.style_interner()),
            memo: HashMap::new(),
        }
    }

    /// `style` with `break-before: page(master)`: a block whose pages are
    /// pages of that master (SPEC §7.1).
    pub(crate) fn on_master(&mut self, style: &ComputedStyle, master: &EcoString) -> ComputedStyle {
        let key = (style.clone(), master.clone());
        if let Some(found) = self.memo.get(&key) {
            return found.clone();
        }
        let id = builtin_id!("break-before");
        let page = Name::new("page").expect("an identifier");
        let master_name = Name::new(master).expect("master names are identifiers");
        let value = DeclValue::Value(Declared::Call(
            page,
            EcoVec::from([Declared::Keyword(master_name)]),
        ));
        let asked = self.styler.compute(None, [(id, &value)]);
        let out = self.styler.adopt(style, &asked, &[id]);
        self.memo.insert(key, out.clone());
        out
    }

    /// `style`, an element's on a step, with what the Sequence stage gave
    /// the element (`sequenced`, from `before`, the style stage's style):
    /// the page master of its slide (`break-before`), its float's place
    /// (`placement`), a slide's mark (`running-mark`) and where a slide's
    /// content stands (`align-content`), where the Sequence stage changed
    /// them and the step does not.
    pub(crate) fn sequenced(
        &mut self,
        props: &Properties,
        style: &ComputedStyle,
        sequenced: &ComputedStyle,
        before: &ComputedStyle,
    ) -> ComputedStyle {
        let ids: Vec<_> = [
            builtin_id!("break-before"),
            builtin_id!("placement"),
            builtin_id!("running-mark"),
            builtin_id!("align-content"),
        ]
        .into_iter()
        .filter(|&id| {
            sequenced.get(props, id) != before.get(props, id)
                && style.get(props, id) == before.get(props, id)
        })
        .collect();
        if ids.is_empty() {
            return style.clone();
        }
        self.styler.adopt(style, sequenced, &ids)
    }

    /// `style` with `running-mark: true`: a slide's, which marks its
    /// pages (D-1638-1).
    pub(crate) fn marked(&mut self, style: &ComputedStyle) -> ComputedStyle {
        let key = (style.clone(), EcoString::from("running-mark: true"));
        if let Some(found) = self.memo.get(&key) {
            return found.clone();
        }
        let id = builtin_id!("running-mark");
        let value = DeclValue::Value(Declared::Value(Value::Bool(true)));
        let asked = self.styler.compute(None, [(id, &value)]);
        let out = self.styler.adopt(style, &asked, &[id]);
        self.memo.insert(key, out.clone());
        out
    }

    /// `style` with `placement: here`: a float set where it is written
    /// (SPEC §7.5), as the floats of slides are.
    pub(crate) fn here(&mut self, style: &ComputedStyle) -> ComputedStyle {
        let key = (style.clone(), EcoString::from("placement: here"));
        if let Some(found) = self.memo.get(&key) {
            return found.clone();
        }
        let id = builtin_id!("placement");
        let value = DeclValue::Value(Declared::Keyword(Name::new("here").expect("an identifier")));
        let asked = self.styler.compute(None, [(id, &value)]);
        let out = self.styler.adopt(style, &asked, &[id]);
        self.memo.insert(key, out.clone());
        out
    }

    /// `style` with `align-content: value`: where a slide's content stands
    /// (SPEC §11.3, D-1634-1), as the Sequence stage resolves it.
    pub(crate) fn align_content(&mut self, style: &ComputedStyle, value: &str) -> ComputedStyle {
        let key = (style.clone(), eco_format!("align-content: {value}"));
        if let Some(found) = self.memo.get(&key) {
            return found.clone();
        }
        let id = builtin_id!("align-content");
        let word = DeclValue::Value(Declared::Keyword(Name::new(value).expect("an identifier")));
        let asked = self.styler.compute(None, [(id, &word)]);
        let out = self.styler.adopt(style, &asked, &[id]);
        self.memo.insert(key, out.clone());
        out
    }

    /// `style` with a `min-height` of `height`: a live region's, which
    /// keeps the box its `reserve` gives it (SPEC §10.6).
    pub(crate) fn at_least(
        &mut self,
        style: &ComputedStyle,
        height: folio_component::Abs,
    ) -> ComputedStyle {
        let key = (
            style.clone(),
            eco_format!("min-height: {:x}", height.to_pt().to_bits()),
        );
        if let Some(found) = self.memo.get(&key) {
            return found.clone();
        }
        let id = builtin_id!("min-height");
        let value = DeclValue::Value(Declared::Value(Value::Length(height.into())));
        let asked = self.styler.compute(None, [(id, &value)]);
        let out = self.styler.adopt(style, &asked, &[id]);
        self.memo.insert(key, out.clone());
        out
    }

    /// `style` with the `break-before` of `from`: a block that takes the
    /// page break another asks for, as a deck section's heading in a
    /// handout takes its first slide's (SPEC §10.4).
    pub(crate) fn break_of(
        &mut self,
        style: &ComputedStyle,
        from: &ComputedStyle,
    ) -> ComputedStyle {
        self.styler
            .adopt(style, from, &[builtin_id!("break-before")])
    }

    /// `style` with `break-before: auto`.
    pub(crate) fn no_break(&mut self, style: &ComputedStyle) -> ComputedStyle {
        let key = (style.clone(), EcoString::from("break-before: auto"));
        if let Some(found) = self.memo.get(&key) {
            return found.clone();
        }
        let id = builtin_id!("break-before");
        let value = DeclValue::Value(Declared::Keyword(Name::new("auto").expect("an identifier")));
        let asked = self.styler.compute(None, [(id, &value)]);
        let out = self.styler.adopt(style, &asked, &[id]);
        self.memo.insert(key, out.clone());
        out
    }

    /// Gives the style interner the styles made.
    pub(crate) fn finish(self) {
        self.styler.finish();
    }
}

/// What selectors see of child `i` of `siblings`, as the style walk sees
/// it: for matching selectors outside the walk, those of `:step` rules
/// (SPEC §10.2) and of rules on component states (§3.2). `cells` gives
/// the places of a grid's blocks ([`cell_places`]).
pub(crate) fn plain_view(
    siblings: &[Child<'_>],
    i: usize,
    role: Role,
    needs: &Needs,
    cells: &HashMap<Location, CellPlace>,
) -> NodeView {
    plain_view_with(siblings, i, role, needs, cells, true)
}

/// [`plain_view`], with previous siblings only if `prev`: those of a
/// previous sibling are not seen.
fn plain_view_with(
    siblings: &[Child<'_>],
    i: usize,
    role: Role,
    needs: &Needs,
    cells: &HashMap<Location, CellPlace>,
    prev: bool,
) -> NodeView {
    let name = name_of(siblings[i]);
    let own = needs.of(&name);
    let need = own.need(role);
    let body = body_range(siblings);
    let full = if body.contains(&i) {
        let kind = kind_of(siblings[i]);
        let counted = |j: &usize| kind_of(siblings[*j]) == kind;
        let rank = || {
            (body.start..=i)
                .filter(|j| counted(j) && matches!(siblings[*j], Child::Element(_)))
                .count()
        };
        let cell = match siblings[i] {
            Child::Element(element) => cells.get(&element.location).copied(),
            Child::Part(..) => None,
        };
        Position {
            first: need.first && !(body.start..i).any(|j| counted(&j)),
            last: need.last && !(i + 1..body.end).any(|j| counted(&j)),
            index: if need.index {
                u32::try_from(rank()).unwrap_or(u32::MAX)
            } else {
                0
            },
            cell: cell.map(|cell| need.place(cell)).unwrap_or_default(),
            ..Position::default()
        }
    } else {
        Position::default()
    };
    let prev = plain_previous(siblings, i, if prev { need.prev } else { 0 })
        .map(|j| plain_view_with(siblings, j, Role::Context, needs, cells, false))
        .collect();
    let children = if need.children {
        plain_children(siblings[i])
            .map(|c| {
                let name = name_of(c);
                let fields = &needs.of(&name).fields;
                subject(c, name, fields)
            })
            .collect()
    } else {
        EcoVec::new()
    };
    NodeView {
        pos: need.position(full),
        prev,
        children,
        subject: subject(siblings[i], name, &own.fields),
    }
}

/// The `count` siblings before child `i` that `+` steps through, nearest
/// first, by index: none for a part.
pub(crate) fn plain_previous(
    siblings: &[Child<'_>],
    i: usize,
    count: usize,
) -> impl Iterator<Item = usize> {
    let body = body_range(siblings);
    let from = if body.contains(&i) { body.start } else { i };
    let kind = kind_of(siblings[i]);
    (from..i)
        .rev()
        .filter(move |j| kind_of(siblings[*j]) == kind)
        .take(count)
}

/// The children of a child that `:has(..)` tests, in order.
pub(crate) fn plain_children(child: Child<'_>) -> impl Iterator<Item = Child<'_>> {
    child.children().into_iter().filter(|c| !is_transparent(*c))
}

impl<'a> Child<'a> {
    /// The children of this child, for walks outside the style stage.
    pub(crate) fn nodes(self) -> Vec<Child<'a>> {
        self.children()
    }
}

/// A call that names fields, and where it wrote them ([`calls_in`]).
#[derive(Debug, Clone, Eq, PartialEq, Hash)]
struct Call {
    span: Span,
    /// The name it calls.
    callee: EcoString,
    fields: EcoVec<Written>,
}

/// A field, or an entry of a dictionary literal given as one, and where a
/// call wrote it ([`calls_in`]).
#[derive(Debug, Clone, Eq, PartialEq, Hash)]
struct Written {
    /// The field, with its scope: `override@markscheme`.
    key: EcoString,
    /// The entry of the dictionary literal.
    entry: Option<EcoString>,
    span: Span,
}

/// The tokens set around a node and the rules it matches that set some.
type ScopeKey = (Option<Arc<TokenScope>>, Vec<u32>);

/// A trailer's declaration, its element, the component whose sheet holds
/// it and the tokens set where it is compiled again.
type TrailerKey = (
    SyntaxNode,
    QualifiedName,
    Option<Name>,
    Option<Arc<TokenScope>>,
);
