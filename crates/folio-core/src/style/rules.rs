//! The rules of a build (SPEC §5.1): the stylesheets it reads, with their
//! origins, tokens, compiled selectors and evaluated declarations, in
//! cascade order.

use std::cell::{Cell, RefCell};
use std::collections::{BTreeMap, BTreeSet, HashMap, HashSet};
use std::sync::{Arc, LazyLock};

use ecow::{EcoString, EcoVec, eco_format};
use folio_component::{Body, Effect, FieldType, Name, PropertyType, QualifiedName, Target};
use folio_syntax::ast::{self, AstNode, SimpleSelector, StyleItem};
use folio_syntax::{FileId, Source, Span, SyntaxKind, SyntaxNode};

use super::base::Precompiled;
use super::props::{
    Applies, GroupId, PropId, Properties, Property, applies_to, by_group, confusable,
    not_implemented,
};
use super::selector::{
    Asked, AttrTest, Compound, Needs, NodeName, NodeView, Position, Pseudo, Selector, Specificity,
    Subject,
};
use super::slide_footer::SlideFooter;
use super::template::{Compile, TEMPLATE_PARTS, Template};
use super::value::{Declared, TokenDef, Tokens, Values, ValuesCx, check_property, coerce, compute};
use crate::component::{ComponentHost, ComponentText, Kind, Reason, Undeclared};
use crate::db::{Build, Db, Project, component_host, source_file};
use crate::diag::{self, Diagnostic};
use crate::eval;
use crate::layout::AlignContent;
use crate::model::{builtin, builtins};
use crate::pipeline::slides::{
    ALIGN_AREAS, Area, DEFAULT_SLIDE_SIZE, Placeholder, PptxTemplate, SlideLayout, SlideMaster,
    SlideSheet, checked_slide_size,
};
use crate::project::{Manifest, ProjectPath};
use crate::variants::condition;

/// Where a rule comes from. Later origins win over earlier ones, whatever
/// their specificity (SPEC §5.1).
#[derive(Debug, Copy, Clone, Eq, PartialEq, Ord, PartialOrd, Hash)]
pub enum Origin {
    /// The initial values of built-in and component properties.
    Default,
    /// The core's base stylesheet ([`BASE_STYLESHEET`]): the look of the
    /// built-in elements in a project that does not restyle them.
    Base,
    /// The default stylesheets of the components in use, `@variant` and
    /// `@target` blocks in them included (SPEC §3.2).
    ComponentDefault,
    /// A stylesheet another stylesheet imports.
    Theme,
    /// A project stylesheet (`project.styles`).
    Project,
    /// A variant's overlay: its stylesheets, and `@variant` blocks.
    Variant,
    /// An `@target` block.
    Target,
    /// The overrides stylesheet (`formatting.overrides-sheet`, SPEC §5.4).
    Overrides,
    /// Local overrides in content: scoped rules, `override` fields and
    /// layout hints (SPEC §5.4).
    Local,
}

impl Origin {
    /// Its name in the styles editors show: the language server's
    /// `folio/styles` and `folio-node`'s `Project.styles`.
    pub fn name(self) -> &'static str {
        match self {
            Self::Default => "default",
            Self::Base => "base",
            Self::ComponentDefault => "component",
            Self::Theme => "theme",
            Self::Project => "project",
            Self::Variant => "variant",
            Self::Target => "target",
            Self::Overrides => "overrides",
            Self::Local => "local",
        }
    }
}

/// A rule's place in the cascade: origin, then specificity, then source
/// order. A rule with a higher priority wins.
#[derive(Debug, Copy, Clone, Eq, PartialEq, Ord, PartialOrd, Hash)]
pub struct Priority {
    /// Where it comes from.
    pub origin: Origin,
    /// Its selector's specificity.
    pub specificity: Specificity,
    /// Its position in source order, across the stylesheets of a build.
    pub order: u32,
}

/// A compiled rule with one selector. A rule with a selector list becomes
/// one rule per selector.
#[derive(Debug, Clone, Eq, PartialEq, Hash)]
pub struct Rule {
    /// What it styles.
    pub selector: Selector,
    /// Its place in the cascade.
    pub priority: Priority,
    /// Its declarations, in source order.
    pub declarations: EcoVec<Decl>,
    /// The rule in its stylesheet.
    pub span: Span,
    /// Its selector in its stylesheet: one of the rule's selector list.
    pub selector_span: Span,
}

/// A declaration: a property and its value.
#[derive(Debug, Clone, Eq, PartialEq, Hash)]
pub struct Decl {
    /// The property.
    pub prop: PropId,
    /// The value.
    pub value: DeclValue,
    /// The declaration in its stylesheet.
    pub span: Span,
}

/// The value of a declaration.
#[derive(Debug, Clone, Eq, PartialEq, Hash)]
pub enum DeclValue {
    /// A value, computed per element.
    Value(Declared),
    /// A render template (SPEC §5.3): the declaration, which the template
    /// stage expands per element.
    Template(SyntaxNode),
    /// The `content` of page furniture that holds graphic primitives
    /// (D-2058-1): its value, each primitive a call that names its place,
    /// and the declaration, which the primitives are compiled from.
    Drawn(Declared, SyntaxNode),
}

impl DeclValue {
    /// The value, unless it is a template.
    pub fn declared(&self) -> Option<&Declared> {
        match self {
            Self::Value(value) | Self::Drawn(value, _) => Some(value),
            Self::Template(_) => None,
        }
    }
}

/// A rule with a `:step(..)` pseudo-class: collected by the style stage and
/// applied per step by step styling (SPEC §2.1, §10.2).
#[derive(Debug, Clone, Eq, PartialEq, Hash)]
pub struct StepRule {
    /// The rule, with the step pseudo-class removed from its selector.
    pub rule: Rule,
    /// The steps: first and last, `None` where a range is open.
    pub steps: Steps,
}

/// The steps of a `:step(..)` pseudo-class: first and last, `None` where a
/// range is open.
pub type Steps = EcoVec<(Option<u64>, Option<u64>)>;

/// The states that a compound names, by the compound they stand on: its own
/// under `None`, those of the child of a `:has(..)` under the index of that
/// pseudo-class.
type NamedStates = Vec<(Option<usize>, EcoVec<Name>)>;

/// Where in a selector a compound stands.
#[derive(Debug, Clone, Default)]
struct Place {
    /// Whether it is the selector's subject: its last compound.
    subject: bool,
    /// Whether it is in a `:not(..)`, or in a `:has(..)` in one.
    negated: bool,
    /// For the compound of a `:not(..)`, the name in the compound the
    /// `:not(..)` stands on, which it tests too.
    outer: Option<NodeName>,
}

/// The compounds of a selector that name states, from the left, each with
/// those its element must be in.
pub type AskedStates = EcoVec<(Asked, EcoVec<Name>)>;

/// A rule on component states (SPEC §3.2, §3.5, D-1712-1): a rule whose
/// selector names states that an element's component declares, on its
/// subject (`slider:dragging`), on an earlier compound (`score:won +
/// paragraph`) or in a `:has(..)`. The style stage collects it, and it
/// applies to an element only while the elements it names are in all their
/// states ([`super::state_styles`]). It sets paint properties and
/// `state-effect` only, so a change of state repaints without layout.
#[derive(Debug, Clone, Eq, PartialEq, Hash)]
pub struct StateRule {
    /// The rule, with the state pseudo-classes removed from its selector
    /// and counted in its specificity.
    pub rule: Rule,
    /// The compounds that name states, from the left, each with those its
    /// element must be in, each once, as written. Never empty.
    pub states: AskedStates,
}

/// The rules of a build, in cascade order.
#[derive(Debug, Clone, Eq, PartialEq)]
pub struct Cascade {
    /// The properties the build knows.
    pub properties: Arc<Properties>,
    /// The rules that apply, lowest priority first.
    pub rules: EcoVec<Rule>,
    /// The `:step` rules, collected for step styling.
    pub step_rules: EcoVec<StepRule>,
    /// The rules on component states, collected for state styling.
    pub state_rules: EcoVec<StateRule>,
    /// What the rules need to see of nodes.
    pub needs: Needs,
    /// The token definitions, in source order; `Tokens::new` ranks them
    /// by origin.
    tokens: EcoVec<(EcoString, TokenDef)>,
    /// The rules by the key of their subject compound.
    index: BTreeMap<IndexKey, Vec<u32>>,
    /// The names of slots and content fields, which selectors can name.
    parts: BTreeSet<Name>,
    /// The render templates of the build's stylesheets and components
    /// (SPEC §5.3), compiled, in no particular order: `template::choose`
    /// picks by element, name and priority.
    pub(super) templates: EcoVec<Arc<Template>>,
    /// The properties no target reads that the stylesheets' declarations
    /// have reported: the styles stage reports each of the others once
    /// more at most, so each is reported once per build ([`by_group`]).
    pub(super) reported: BTreeSet<QualifiedName>,
    /// The elements at whose `width` the stylesheets' declarations have
    /// warned that it has no effect: the text stage does not warn of them
    /// again.
    pub(super) width_reported: BTreeSet<QualifiedName>,
    /// What the stylesheets say of slides (SPEC §11.3): the slide masters
    /// and layouts.
    pub slides: Arc<SlideSheet>,
    /// What the stylesheets map to the Office theme (SPEC §11.2).
    pub theme: Arc<super::ExportTheme>,
    /// Whether an `@target` block of the build's stylesheets, or of a
    /// component's default stylesheet, applies to it: whether the build
    /// styled without its target's overlays may differ in its rules (SPEC
    /// §6.1).
    pub target_overlays: bool,
    /// The rules that the `title` and `body` placeholders of each of the
    /// build's slide masters make, in the order of [`SlideSheet::masters`]
    /// (SPEC §11.3).
    pub(super) slide_placeholders: EcoVec<MasterRules>,
    /// The tokens each rule sets for the subtree of what it matches, by
    /// the rule's span (SPEC §5.1, D-1636-1).
    pub(super) scoped_tokens: Arc<HashMap<Span, EcoVec<ScopedToken>>>,
    /// The declarations whose values use tokens, by their span: those a
    /// token set for a subtree may change there ([`TokenUse`]).
    pub(super) token_uses: Arc<HashMap<UseKey, TokenUse>>,
    /// The render templates whose values use tokens, by their
    /// [`TemplateKey`]: those a token set for a subtree may change there
    /// ([`ScopedTemplate`]).
    pub(super) scoped_templates: Arc<HashMap<TemplateKey, ScopedTemplate>>,
}

/// What a render template whose values use tokens is found by: its span,
/// with its element and name, since components' default sheets can share
/// spans with each other (#1662).
pub(super) type TemplateKey = (Span, QualifiedName, Option<Name>);

/// The [`TemplateKey`] of a compiled template.
pub(super) fn template_key(template: &Template) -> TemplateKey {
    (
        template.span,
        template.element.clone(),
        template.name.clone(),
    )
}

/// A render template whose values use tokens, which the style walk
/// compiles again for a subtree that sets one of them (D-1636-1).
#[derive(Debug, Clone, Eq, PartialEq, Hash)]
pub(super) struct ScopedTemplate {
    /// The `RenderBlock` node.
    pub(super) node: SyntaxNode,
    /// The stylesheet it is in, or its component's sheet's path.
    pub(super) file: ProjectPath,
}

/// What a declaration that uses tokens is found by ([`Cascade::token_uses`]):
/// its span, and for a declaration of a component's default sheet, whose
/// spans every other such sheet may share, its rule's place in source
/// order.
pub(super) type UseKey = (Span, Option<u32>);

/// The [`UseKey`] of a declaration at `span` in the rule at `order`.
pub(super) fn use_key(span: Span, order: Option<u32>) -> UseKey {
    (span, order.filter(|_| span.id() == Some(FileId::DETACHED)))
}

/// A token that a rule sets for the subtree of the elements it matches:
/// `slide.solo { $mode: $mode-solo; }` (SPEC §5.1, D-1636-1).
#[derive(Debug, Clone, Eq, PartialEq, Hash)]
pub(super) struct ScopedToken {
    /// Its name, without the `$`.
    pub(super) name: EcoString,
    /// The `TokenDecl` node.
    pub(super) node: SyntaxNode,
    /// The stylesheet it is in.
    pub(super) file: ProjectPath,
}

/// A declaration whose value uses tokens, which the style walk evaluates
/// again at an element whose subtree sets one of them (D-1636-1).
#[derive(Debug, Clone, Eq, PartialEq, Hash)]
pub(super) struct TokenUse {
    /// The `Declaration` node.
    pub(super) node: SyntaxNode,
    /// The stylesheet it is in.
    pub(super) file: ProjectPath,
    /// Whether the rule applies to the build.
    pub(super) applies: bool,
}

impl Cascade {
    /// The placeholder rules of a slide's master (SPEC §11.3): of the last
    /// master of the name `name` gives, or where it names none, of the
    /// deck's, the last master of the name `deck` gives, or else the last
    /// master, as the Sequence stage chooses them. `None` where the build
    /// defines no master.
    pub(super) fn placeholders_of(
        &self,
        name: Option<&str>,
        deck: Option<&str>,
    ) -> Option<&MasterRules> {
        let named = |name: Option<&str>| {
            let name = name?;
            self.slide_placeholders
                .iter()
                .rev()
                .find(|m| m.name.as_str() == name)
        };
        named(name)
            .or_else(|| named(deck))
            .or_else(|| self.slide_placeholders.last())
    }
}

/// The rules a slide master's placeholders make (SPEC §11.3), by their
/// index in [`Cascade::rules`]: no selector matches them, and the style
/// walk applies them, where they rank as the master does among the rules.
#[derive(Debug, Clone, Eq, PartialEq, Hash)]
pub(super) struct MasterRules {
    /// The master's name.
    pub(super) name: EcoString,
    /// The rules of its `title` placeholder, which the walk applies to the
    /// elements whose `slide-role` is `title` on its slides.
    pub(super) title: EcoVec<u32>,
    /// The rules of its `body` placeholder, which the walk applies to the
    /// `doc` element of a deck whose master it is, and to a slide whose
    /// `slide-master` makes it that slide's master.
    pub(super) body: EcoVec<u32>,
}

impl MasterRules {
    /// Whether its placeholders make no rule.
    pub(super) fn is_empty(&self) -> bool {
        self.title.is_empty() && self.body.is_empty()
    }
}

/// What a subject compound requires most selectively.
#[derive(Debug, Clone, Eq, PartialEq, Ord, PartialOrd, Hash)]
enum IndexKey {
    Label(EcoString),
    Class(EcoString),
    Name(NodeName),
    Any,
}

impl IndexKey {
    fn of(compound: &Compound) -> Self {
        if let Some(label) = &compound.label {
            Self::Label(label.clone())
        } else if let Some(class) = compound.classes.first() {
            Self::Class(class.clone())
        } else if let Some(name) = &compound.name {
            Self::Name(name.clone())
        } else {
            Self::Any
        }
    }
}

impl Cascade {
    /// The rules that may match a node with a name, classes and label, by
    /// index, lowest priority first.
    pub fn candidates(
        &self,
        name: &NodeName,
        classes: &[EcoString],
        label: Option<&EcoString>,
    ) -> Vec<u32> {
        let mut out = Vec::new();
        let mut take = |key: IndexKey| {
            if let Some(rules) = self.index.get(&key) {
                out.extend_from_slice(rules);
            }
        };
        take(IndexKey::Any);
        take(IndexKey::Name(name.clone()));
        for class in classes {
            take(IndexKey::Class(class.clone()));
        }
        if let Some(label) = label {
            take(IndexKey::Label(label.clone()));
        }
        out.sort_unstable();
        out.dedup();
        out
    }

    /// Whether a rule styles the part `name`.
    pub(super) fn names_part(&self, name: &str) -> bool {
        let part = Name::new(name).map(|name| IndexKey::Name(NodeName::Part(name)));
        part.is_some_and(|key| self.index.contains_key(&key))
    }

    /// The token table, for rules compiled later: scoped rules in content.
    pub(super) fn tokens(&self) -> Tokens {
        Tokens::new(self.tokens.iter().cloned())
    }
}

/// The core's base stylesheet (SPEC §5.1): the lowest origin of every
/// build's cascade, which gives the built-in elements a readable look.
/// Every other stylesheet wins over it. Builds take its rules compiled
/// ahead of time (`base_rules.rs`, which the test `base_rules` keeps in
/// step with this text), not this text.
pub const BASE_STYLESHEET: &str = include_str!("base.fsty");

/// The path that function calls in the base stylesheet would see as their
/// file. It has none, so the path only has to be a valid one.
const BASE_PATH: &str = "folio-base.fsty";

/// The base stylesheet, parsed for [`base_from_source`]. Its spans are
/// detached: it is in no project, and it has nothing to report.
fn base_sheet() -> &'static Source {
    static BASE: LazyLock<Source> = LazyLock::new(|| Source::detached_stylesheet(BASE_STYLESHEET));
    &BASE
}

/// The rules of a build: those of the base stylesheet, of its project
/// stylesheets and their imports, of its variant's overlays, and of the
/// overrides sheet, with the `@variant` and `@target` blocks that apply to
/// it. Reports errors in the rules of every block, whether or not it
/// applies.
///
/// Reads no content file, so an edit to content does not re-run it.
#[salsa::tracked(returns(ref))]
pub fn cascade(db: &dyn Db, build: Build<'_>) -> Cascade {
    // A layout pass and a step of a deck have the build's rules.
    let base = build.base(db);
    if base != build {
        return cascade(db, base).clone();
    }
    let project = build.project(db);
    let host = component_host(db, project).as_ref();
    let gather = Gather::of_build(db, build, host);

    let properties = Arc::new(Properties::new(host, gather.office.iter().cloned()));
    let tokens = Tokens::new(gather.tokens.iter().cloned());
    tokens.report_cycles(db);
    let parts = part_names(host);
    let values = ValuesCx {
        db,
        project,
        tokens: &tokens,
    };
    let cx = Compiler::new(values, host, &properties, &parts);

    let (mut rules, target_overlays) = precompiled_rules(&cx, &gather);
    let written = cx.compile_rules(&gather.rules);
    rules.extend(written.rules);
    let slides = cx.compile_slides(&gather.slides, build.target(db));
    let theme = cx.compile_theme(&gather.exports);
    let placeholders = placeholder_rules(&slides.masters, &mut rules);
    rules.sort_by_key(|r| r.priority);
    let mut templates = cx.compile_templates(&gather.renders);
    let RuleIndex {
        needs,
        index,
        slide_placeholders,
    } = RuleIndex::new(&rules, &placeholders, &slides.masters);

    let reported = cx.reported.take();
    let width_reported = cx.width_reported.take();
    let scoped_tokens = cx.scoped_tokens.take();
    let mut token_uses = cx.token_uses.take();
    // Only declarations and templates that a set token can reach are kept.
    if scoped_tokens.is_empty() {
        token_uses = HashMap::new();
        templates.scoped = HashMap::new();
    }
    Cascade {
        scoped_tokens: Arc::new(scoped_tokens),
        token_uses: Arc::new(token_uses),
        scoped_templates: Arc::new(templates.scoped),
        properties,
        rules: rules.into_iter().collect(),
        step_rules: written.steps.into_iter().collect(),
        state_rules: written.states.into_iter().collect(),
        needs,
        tokens: gather.tokens.into_iter().collect(),
        index,
        parts,
        templates: templates.compiled,
        reported,
        width_reported,
        slides: Arc::new(slides.into_sheet()),
        theme: Arc::new(theme),
        slide_placeholders,
        target_overlays,
    }
}

/// The stylesheets a build names, in cascade order: those the project and
/// the variant list, then the overrides sheet.
fn listed_sheets<'db>(db: &'db dyn Db, build: Build<'db>) -> Vec<(&'db ProjectPath, Origin)> {
    let project = build.project(db);
    let mut sheets: Vec<(&ProjectPath, Origin)> =
        crate::package::listed_styles(db, project, build.variant(db).clone())
            .iter()
            .map(|listed| {
                let origin = match listed.overlay {
                    true => Origin::Variant,
                    false => Origin::Project,
                };
                (&listed.path, origin)
            })
            .collect();
    if let Some(path) = &project.manifest(db).formatting.overrides_sheet {
        sheets.push((&path.v, Origin::Overrides));
    }
    sheets
}

/// The rules compiled ahead of time, of the base stylesheet and of the
/// components' default sheets, and whether an `@target` block of any of
/// the build's stylesheets applies to it ([`Cascade::target_overlays`]).
fn precompiled_rules(cx: &Compiler<'_>, gather: &Gather<'_>) -> (Vec<Rule>, bool) {
    let mut rules = super::base::rules(cx.db, cx.properties, cx.host);
    let mut targeted = gather.targeted;
    for &(sheet, offset) in &gather.precompiled {
        let (sheet_rules, sheet_targeted) = super::base::component_rules(
            cx.db,
            cx.properties,
            sheet,
            offset,
            gather.variant.as_ref(),
            gather.target,
        );
        rules.extend(sheet_rules);
        targeted |= sheet_targeted;
    }
    (rules, targeted)
}

/// Whether a syntax node writes a token.
pub(super) fn has_token(node: &SyntaxNode) -> bool {
    node.cast::<ast::TokenName<'_>>().is_some() || node.children().any(has_token)
}

/// The name that the rules of a slide master's `title` placeholder have as
/// their subject: the name of no node, so that no selector matches them.
const SLIDE_TITLE: &str = "slide-title-placeholder";

/// The name that the rules of a slide master's `body` placeholder have as
/// their subject, as [`SLIDE_TITLE`] for `title`.
const SLIDE_BODY: &str = "slide-body-placeholder";

/// A rule made from a placeholder of a slide master, found among the
/// sorted rules by its priority and the name of its subject.
struct PlaceholderRule {
    priority: Priority,
    /// Its subject: [`SLIDE_TITLE`] or [`SLIDE_BODY`].
    name: NodeName,
    /// Whether it is of the `title` placeholder, not of `body`.
    title: bool,
    /// The place of its master among the build's slide masters.
    master: usize,
}

/// Adds the rules of the slide masters' placeholders to `rules`.
///
/// The placeholders of each slide master style the text of its slides
/// where the master stands in the cascade (SPEC §11.3): `body` as a rule
/// on the `doc` element, or on a slide on another master than the deck's,
/// `title` on the elements whose `slide-role` is `title`, all in a build
/// whose `presentation` is `deck`. Their rules match nothing; the walk
/// applies them.
fn placeholder_rules(
    masters: &[(SlideMaster, Origin, u32)],
    rules: &mut Vec<Rule>,
) -> Vec<PlaceholderRule> {
    let mut out = Vec::new();
    for (m, (master, origin, order)) in masters.iter().enumerate() {
        for placeholder in &master.placeholders {
            let (title, subject) = match placeholder.name.as_str() {
                "title" => (true, SLIDE_TITLE),
                "body" => (false, SLIDE_BODY),
                _ => continue,
            };
            let name = NodeName::Part(Name::new(subject).expect("an identifier"));
            let selector = Selector {
                steps: EcoVec::from([(
                    None,
                    Compound {
                        name: Some(name.clone()),
                        ..Compound::default()
                    },
                )]),
            };
            let priority = Priority {
                origin: *origin,
                specificity: selector.specificity(),
                order: *order,
            };
            out.push(PlaceholderRule {
                priority,
                name,
                title,
                master: m,
            });
            let span = placeholder.rule.span();
            rules.push(Rule {
                selector,
                priority,
                declarations: placeholder.declarations.clone(),
                span,
                selector_span: span,
            });
        }
    }
    out
}

/// What the sorted rules of a cascade are found by.
struct RuleIndex {
    /// [`Cascade::needs`].
    needs: Needs,
    /// [`Cascade::index`].
    index: BTreeMap<IndexKey, Vec<u32>>,
    /// [`Cascade::slide_placeholders`].
    slide_placeholders: EcoVec<MasterRules>,
}

impl RuleIndex {
    /// Indexes the rules, sorted by priority, with those that the slide
    /// masters' placeholders made among them.
    fn new(
        rules: &[Rule],
        placeholders: &[PlaceholderRule],
        masters: &[(SlideMaster, Origin, u32)],
    ) -> Self {
        let mut needs = Needs::default();
        let mut index: BTreeMap<IndexKey, Vec<u32>> = BTreeMap::new();
        let mut slide_placeholders: EcoVec<MasterRules> = masters
            .iter()
            .map(|(m, ..)| MasterRules {
                name: m.name.clone(),
                title: EcoVec::new(),
                body: EcoVec::new(),
            })
            .collect();
        for (i, rule) in rules.iter().enumerate() {
            // The placeholders' rules match nothing: the walk applies them.
            let placeholder = placeholders.iter().find(|p| {
                p.priority == rule.priority
                    && rule.selector.subject().name.as_ref() == Some(&p.name)
            });
            if let Some(placeholder) = placeholder {
                let rules = &mut slide_placeholders.make_mut()[placeholder.master];
                if placeholder.title {
                    rules.title.push(i as u32);
                } else {
                    rules.body.push(i as u32);
                }
                continue;
            }
            needs.add(&rule.selector);
            index
                .entry(IndexKey::of(rule.selector.subject()))
                .or_default()
                .push(i as u32);
        }
        Self {
            needs,
            index,
            slide_placeholders,
        }
    }
}

/// The render templates of a cascade.
#[derive(Default)]
struct Templates {
    /// [`Cascade::templates`].
    compiled: EcoVec<Arc<Template>>,
    /// [`Cascade::scoped_templates`].
    scoped: HashMap<TemplateKey, ScopedTemplate>,
}

impl Templates {
    /// Adds a template compiled from `render`, a block of `file`.
    fn add(&mut self, template: Template, render: ast::RenderBlock<'_>, file: &ProjectPath) {
        let node = render.to_untyped();
        if has_token(node) {
            self.scoped.insert(
                template_key(&template),
                ScopedTemplate {
                    node: node.clone(),
                    file: file.clone(),
                },
            );
        }
        self.compiled.push(Arc::new(template));
    }
}

/// What the cascade gathers of slides before it is compiled.
#[derive(Default)]
struct PendingSlides {
    /// The slide masters that apply, each with its origin and order.
    masters: Vec<(SlideMaster, Origin, u32)>,
    /// The slide layouts that apply, each with its origin.
    layouts: Vec<(SlideLayout, Origin)>,
}

impl PendingSlides {
    /// The masters and layouts of components' sheets with those the
    /// project's sheets define again, whole, left out (D-2047-1). The
    /// project's layouts come first, as the first layout is the one of a
    /// slide that names none; its masters are last already, as the last
    /// master is the deck's.
    fn replaced(mut self) -> Self {
        let component = |origin: Origin| origin == Origin::ComponentDefault;
        let own: HashSet<EcoString> = (self.masters.iter())
            .filter(|(_, origin, _)| !component(*origin))
            .map(|(m, ..)| m.name.clone())
            .collect();
        self.masters
            .retain(|(m, origin, _)| !component(*origin) || !own.contains(&m.name));
        let own: HashSet<EcoString> = (self.layouts.iter())
            .filter(|(_, origin)| !component(*origin))
            .map(|(l, _)| l.name.clone())
            .collect();
        self.layouts
            .retain(|(l, origin)| !component(*origin) || !own.contains(&l.name));
        self.layouts.sort_by_key(|(_, origin)| component(*origin));
        self
    }

    /// The masters and layouts, without where they stand in the cascade.
    fn into_sheet(self) -> SlideSheet {
        SlideSheet {
            masters: self.masters.into_iter().map(|(m, ..)| m).collect(),
            layouts: self.layouts.into_iter().map(|(l, _)| l).collect(),
        }
    }
}

/// The base stylesheet's rules as compiling `base.fsty` gives them, with
/// the built-in properties: what `base_rules.rs` is written from
/// ([`super::base::rust_of_rules`]). Its diagnostics are reported, so a
/// test can check that the sheet has none.
#[doc(hidden)]
#[salsa::tracked(returns(ref))]
pub fn base_from_source(db: &dyn Db, project: Project) -> EcoVec<Rule> {
    let properties = Properties::new(None, std::iter::empty());
    let parts = part_names(None);
    let tokens = Tokens::new(std::iter::empty());
    let values = ValuesCx {
        db,
        project,
        tokens: &tokens,
    };
    let cx = Compiler::new(values, None, &properties, &parts);
    let path = ProjectPath::new(BASE_PATH).expect("a valid project path");
    let values = Values::new(cx.values, path);
    let sheet = base_sheet()
        .root()
        .cast::<ast::Stylesheet<'_>>()
        .expect("the base stylesheet is a stylesheet");
    let mut out = EcoVec::new();
    let mut order = 0;
    for item in sheet.items() {
        match item {
            StyleItem::Rule(rule) => {
                order += 1;
                let compiled = cx.compile_rule(
                    &values,
                    rule.selectors(),
                    rule.declarations(),
                    Origin::Base,
                    order,
                    Span::detached(),
                );
                cx.lint_rule(&compiled);
                debug_assert!(
                    compiled.steps.is_empty() && compiled.states.is_empty(),
                    "the base sheet has no step or state rules"
                );
                out.extend(compiled.rules.into_iter().map(|mut rule| {
                    rule.selector_span = Span::detached();
                    rule
                }));
            }
            other => diag::report(
                db,
                Diagnostic::error(
                    other.to_untyped().span(),
                    "the base stylesheet holds rules only",
                ),
            ),
        }
    }
    out
}

/// The `@variant` or `@target` block a rule is in: its kind and names.
pub type Block = (EcoString, Vec<EcoString>);

/// A component's default stylesheet compiled from its text: what its
/// precompiled rules are written from.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SheetRules {
    /// The component's name.
    pub component: EcoString,
    /// The component's namespace.
    pub namespace: Name,
    /// The sheet's text.
    pub text: EcoString,
    /// The number of its items that take a place in source order.
    pub items: u32,
    /// Its rules, each with the blocks it is in, outermost first.
    pub rules: Vec<(Vec<Block>, Rule)>,
}

/// The default stylesheets of a project's components as compiling their
/// text gives them, in every block whatever the build: what their
/// precompiled rules are written from
/// ([`super::base::rust_of_component_sheets`]). Its diagnostics are
/// reported, and so is what cannot be compiled ahead of time (tokens,
/// `render` blocks, step rules, Office properties), so a test can check
/// that the sheets have none.
#[doc(hidden)]
#[salsa::tracked(returns(ref))]
pub fn component_sheets_from_source(db: &dyn Db, project: Project) -> EcoVec<SheetRules> {
    let host = component_host(db, project).as_ref();
    let properties = Properties::new(host, std::iter::empty());
    let parts = part_names(host);
    let tokens = Tokens::new(std::iter::empty());
    let values = ValuesCx {
        db,
        project,
        tokens: &tokens,
    };
    let cx = Compiler::new(values, host, &properties, &parts);
    let mut out = EcoVec::new();
    for (component, sheet) in host.into_iter().flat_map(|h| h.stylesheets()) {
        let namespace = component.manifest.namespace();
        let source = Source::detached_stylesheet(sheet.text.as_str());
        // What the host rejects when it parses a sheet: syntax errors,
        // imports, unknown targets. A sheet compiled ahead of time is not
        // parsed by the host, so it is checked here.
        let (errors, _) = source.root().errors_and_warnings();
        for error in errors {
            diag::report(db, Diagnostic::error(Span::detached(), error.message));
        }
        let Some(root) = source.root().cast::<ast::Stylesheet<'_>>() else {
            continue;
        };
        let mut found = Vec::new();
        crate::component::check_items(root.items(), &mut found);
        for (span, message) in found {
            diag::report(db, Diagnostic::error(span, message));
        }
        let path = ProjectPath::new(&format!("folio-component-{namespace}.fsty"))
            .expect("a valid project path");
        let values = Values::new(cx.values, path);
        *cx.own.borrow_mut() = Some(namespace.clone());
        let mut compiled = SheetRules {
            component: component.name().as_str().into(),
            namespace,
            text: sheet.text.clone(),
            items: 0,
            rules: Vec::new(),
        };
        sheet_items(&cx, &values, root.items(), &mut Vec::new(), &mut compiled);
        out.push(compiled);
    }
    out
}

/// Compiles a default sheet's items in `blocks` into `out`.
fn sheet_items<'a>(
    cx: &Compiler<'_>,
    values: &Values<'_>,
    items: impl Iterator<Item = StyleItem<'a>>,
    blocks: &mut Vec<Block>,
    out: &mut SheetRules,
) {
    let refuse = |span: Span, what: &str| {
        diag::report(
            cx.db,
            Diagnostic::error(
                span,
                eco_format!("{what} in a default sheet cannot be compiled ahead of time"),
            ),
        );
    };
    for item in items {
        match item {
            StyleItem::Rule(rule) => {
                out.items += 1;
                for decl in rule.declarations() {
                    if decl.namespace().is_none() && Properties::is_office(decl.property().get()) {
                        refuse(decl.to_untyped().span(), "an Office property");
                    }
                }
                for token in rule.tokens() {
                    refuse(token.to_untyped().span(), "a token set for a subtree");
                }
                let compiled = cx.compile_rule(
                    values,
                    rule.selectors(),
                    rule.declarations(),
                    Origin::ComponentDefault,
                    out.items,
                    Span::detached(),
                );
                cx.lint_rule(&compiled);
                if !compiled.steps.is_empty() {
                    refuse(rule.to_untyped().span(), "a step rule");
                }
                if !compiled.states.is_empty() {
                    refuse(rule.to_untyped().span(), "a state rule");
                }
                // What another component's presence could change: a
                // qualified name outside the component's own namespace.
                for compiled in &compiled.rules {
                    let foreign = |namespace: &Option<Name>| {
                        namespace.as_ref().is_some_and(|n| *n != out.namespace)
                    };
                    let element = compiled.selector.steps.iter().any(|(_, compound)| {
                        compound_names(compound).any(|q| foreign(&q.namespace))
                    });
                    let property = compiled
                        .declarations
                        .iter()
                        .any(|d| foreign(&cx.properties.get(d.prop).name.namespace));
                    if element || property {
                        refuse(rule.to_untyped().span(), "a name of another component");
                    }
                }
                out.rules.extend(compiled.rules.into_iter().map(|mut rule| {
                    rule.selector_span = Span::detached();
                    (blocks.clone(), rule)
                }));
            }
            StyleItem::Overlay(overlay) => {
                let depth = blocks.len();
                for scope in overlay.scopes() {
                    if scope
                        .tests()
                        .iter()
                        .any(|t| matches!(t, ast::ScopeTest::Switches(_)))
                    {
                        refuse(scope.to_untyped().span(), "a test of a switch");
                    }
                    blocks.push((
                        scope.kind().into(),
                        scope.names().map(|n| n.get().into()).collect(),
                    ));
                }
                sheet_items(cx, values, overlay.items(), blocks, out);
                blocks.truncate(depth);
            }
            StyleItem::Token(token) => refuse(token.to_untyped().span(), "a token"),
            StyleItem::Render(render) => refuse(render.to_untyped().span(), "a `render` block"),
            StyleItem::Import(import) => refuse(import.to_untyped().span(), "an import"),
            StyleItem::Export(_) => refuse(item.to_untyped().span(), "an `@export` block"),
            StyleItem::SlideMaster(_) | StyleItem::SlideLayout(_) => {
                refuse(item.to_untyped().span(), "a slide master or layout");
            }
        }
    }
}

/// The qualified element names a compound names, in `:has()` and `:not()`
/// too.
fn compound_names(compound: &Compound) -> Box<dyn Iterator<Item = &QualifiedName> + '_> {
    let own = match &compound.name {
        Some(NodeName::Element(q)) => Some(q),
        _ => None,
    };
    Box::new(
        own.into_iter()
            .chain(compound.pseudos.iter().flat_map(|p| match p {
                Pseudo::Has(inner) | Pseudo::Not(inner) => compound_names(inner),
                _ => Box::new(std::iter::empty()),
            })),
    )
}

/// A rule found while gathering, not yet compiled.
struct Pending {
    node: SyntaxNode,
    file: ProjectPath,
    origin: Origin,
    order: u32,
    /// Whether it is in no block or in blocks that apply to the build.
    applies: bool,
    /// The namespace of the component whose default stylesheet it is in.
    component: Option<Name>,
}

struct Gather<'a> {
    db: &'a dyn Db,
    project: Project,
    host: Option<&'a ComponentHost>,
    manifest: &'a Manifest,
    variant: Option<Name>,
    /// The target whose `@target` blocks apply; `None` for a build styled
    /// without its target's overlays.
    target: Option<Target>,
    /// Whether an `@target` block applies to the build.
    targeted: bool,
    /// The highest origin each stylesheet is reached at (SPEC §5.1): a
    /// file is gathered there, once.
    origins: HashMap<ProjectPath, Origin>,
    /// The namespace of the component whose default stylesheet is being
    /// gathered.
    component: Option<Name>,
    seen: HashSet<ProjectPath>,
    rules: Vec<Pending>,
    /// The `render` blocks, as rules are gathered.
    renders: Vec<Pending>,
    /// The slide masters and layouts, as rules are gathered.
    slides: Vec<Pending>,
    /// The `@export` blocks, as rules are gathered (SPEC §11.2).
    exports: Vec<Pending>,
    tokens: Vec<(EcoString, TokenDef)>,
    office: BTreeSet<Name>,
    order: u32,
    /// The components' default sheets compiled ahead of time, each with
    /// the source order its rules follow.
    precompiled: Vec<(&'static Precompiled, u32)>,
}

impl<'a> Gather<'a> {
    /// Gathers the items of every stylesheet of a build in cascade order,
    /// each file at the highest origin it is reached at.
    fn of_build(db: &'a dyn Db, build: Build<'a>, host: Option<&'a ComponentHost>) -> Self {
        let project = build.project(db);
        let mut gather = Self {
            db,
            project,
            host,
            manifest: project.manifest(db),
            variant: build.variant(db).clone(),
            // None for a build styled without its target's overlays, as a
            // numbering group's common tree is (SPEC §6.1).
            target: (!build.untargeted(db)).then(|| build.target(db)),
            targeted: false,
            origins: HashMap::new(),
            component: None,
            seen: HashSet::new(),
            rules: Vec::new(),
            renders: Vec::new(),
            slides: Vec::new(),
            exports: Vec::new(),
            tokens: Vec::new(),
            office: BTreeSet::new(),
            order: 0,
            precompiled: Vec::new(),
        };
        let sheets = listed_sheets(db, build);
        for &(path, origin) in &sheets {
            gather.reach(path, origin);
        }
        gather.base();
        gather.components();
        for &(path, origin) in &sheets {
            gather.file(path, origin);
        }
        gather
    }

    /// Gathers the base stylesheet, first: its rules are compiled ahead of
    /// time ([`super::base`]), and [`cascade`] takes them; here they only
    /// take their place in source order.
    fn base(&mut self) {
        self.order += super::base::ITEMS;
    }

    /// Gathers the default stylesheets of the components in use, in the
    /// order they are registered (SPEC §3.2, §5.1).
    ///
    /// A package's sheets are files, gathered as the project's are, and the
    /// blocks in them that say how a deck or an Office file is made count
    /// too: slide masters and layouts, and `@export` (D-2047-1).
    fn components(&mut self) {
        for (component, sheet) in self.host.into_iter().flat_map(|h| h.stylesheets()) {
            if !sheet.errors.is_empty() {
                for error in &sheet.errors {
                    diag::report(
                        self.db,
                        Diagnostic::error(Span::detached(), error.clone())
                            .with_hint("the component's default stylesheet is left out"),
                    );
                }
                continue;
            }
            if let Some(precompiled) = sheet.precompiled {
                self.precompiled.push((precompiled, self.order));
                self.order += precompiled.items;
                continue;
            }
            let namespace = component.manifest.namespace();
            let Some(source) = &sheet.source else {
                continue;
            };
            let Some(sheet) = source.root().cast::<ast::Stylesheet<'_>>() else {
                continue;
            };
            let path = ProjectPath::new(&format!("folio-component-{namespace}.fsty"))
                .expect("a valid project path");
            let items: Vec<_> = sheet.items().collect();
            self.component = Some(namespace);
            self.items(&path, &items, Origin::ComponentDefault, true);
            self.component = None;
        }
        for (_, sheets) in self.host.into_iter().flat_map(|h| h.package_sheets()) {
            for path in sheets {
                self.sheet(path, Origin::ComponentDefault);
            }
        }
    }

    /// Records that a stylesheet is reached at an origin, and follows its
    /// imports the first time it is reached.
    fn reach(&mut self, path: &ProjectPath, origin: Origin) {
        let first = match self.origins.get_mut(path) {
            Some(known) => {
                *known = (*known).max(origin);
                false
            }
            None => {
                self.origins.insert(path.clone(), origin);
                true
            }
        };
        if !first {
            return;
        }
        // A package's sheet imports nothing.
        if self.host.is_some_and(|h| h.sheet_component(path).is_some()) {
            return;
        }
        let Some(file) = source_file(self.db, self.project, path.clone()) else {
            return;
        };
        let root = file.source(self.db).root();
        let Some(sheet) = root.cast::<ast::Stylesheet<'_>>() else {
            return;
        };
        let mut imports = Vec::new();
        collect_imports(path, sheet.items(), &mut imports);
        for imported in imports {
            // Imports bring in themes, whatever imports them.
            self.reach(&imported, Origin::Theme);
        }
    }

    /// Gathers a stylesheet, once per build, where it is reached at the
    /// highest origin [`Gather::reach`] found for it. A missing file is
    /// reported by the search for the build's files.
    fn file(&mut self, path: &ProjectPath, origin: Origin) {
        if self.origins.get(path) == Some(&origin) {
            self.sheet(path, origin);
        }
    }

    /// Gathers a stylesheet at an origin, unless it is gathered already.
    /// Names in a package's sheet resolve in the package.
    fn sheet(&mut self, path: &ProjectPath, origin: Origin) {
        if !self.seen.insert(path.clone()) {
            return;
        }
        let Some(file) = source_file(self.db, self.project, path.clone()) else {
            return;
        };
        let root = file.source(self.db).root();
        let Some(sheet) = root.cast::<ast::Stylesheet<'_>>() else {
            diag::report(
                self.db,
                Diagnostic::error(
                    root.span(),
                    eco_format!("`{}` is not a stylesheet", path.as_str()),
                )
                .with_hint("stylesheets are `.fsty` files"),
            );
            return;
        };
        report_misplaced_tokens(self.db, root, None);
        let items: Vec<_> = sheet.items().collect();
        let component = self.host.and_then(|h| h.sheet_component(path));
        let outer = std::mem::replace(&mut self.component, component);
        self.items(path, &items, origin, true);
        self.component = outer;
    }

    fn items(
        &mut self,
        path: &ProjectPath,
        items: &[StyleItem<'_>],
        origin: Origin,
        applies: bool,
    ) {
        for item in items {
            match *item {
                // The host rejects a native component's sheet that imports.
                StyleItem::Import(import) if self.component.is_some() => diag::report(
                    self.db,
                    Diagnostic::error(
                        import.to_untyped().span(),
                        "a package's stylesheet cannot import another",
                    )
                    .with_hint(
                        "`style` in the package's manifest takes a list of stylesheets, read in \
                         that order",
                    ),
                ),
                // An import stands at the top level (SPEC §5.1): the parser
                // makes one in a block a syntax error, so it is never in a
                // block here.
                StyleItem::Import(import) => {
                    debug_assert!(applies, "imports stand at the top level");
                    if let Some(package) = import.path().filter(|p| p.get().starts_with('@')) {
                        diag::report(self.db, package_import(package));
                    } else if let Some(imported) = import_path(path, import) {
                        // Imports bring in themes, whatever imports them.
                        self.file(&imported, Origin::Theme);
                    }
                }
                StyleItem::Token(token) => {
                    if applies {
                        self.tokens.push((
                            token.name().get().into(),
                            TokenDef {
                                node: token.to_untyped().clone(),
                                file: path.clone(),
                                origin,
                                component: self.component.clone(),
                            },
                        ));
                    }
                }
                StyleItem::Rule(rule) => {
                    for decl in rule.declarations() {
                        let name = decl.property();
                        if decl.namespace().is_none()
                            && Properties::is_office(name.get())
                            && let Some(name) = Name::new(name.get())
                        {
                            self.office.insert(name);
                        }
                    }
                    self.order += 1;
                    self.rules.push(Pending {
                        node: rule.to_untyped().clone(),
                        file: path.clone(),
                        origin,
                        order: self.order,
                        applies,
                        component: self.component.clone(),
                    });
                }
                StyleItem::Overlay(overlay) => {
                    let (inner, matches) = self.overlay(overlay, origin);
                    self.targeted |= applies
                        && matches
                        && overlay.scopes().any(|scope| scope.kind() == "target");
                    let inner_items: Vec<_> = overlay.items().collect();
                    self.items(path, &inner_items, inner, applies && matches);
                }
                StyleItem::Render(render) => {
                    self.order += 1;
                    self.renders.push(Pending {
                        node: render.to_untyped().clone(),
                        file: path.clone(),
                        origin,
                        order: self.order,
                        applies,
                        component: self.component.clone(),
                    });
                }
                // Slide masters and layouts (SPEC §11.3), compiled with the
                // cascade.
                StyleItem::SlideMaster(_) | StyleItem::SlideLayout(_) => {
                    self.order += 1;
                    self.slides.push(Pending {
                        node: item.to_untyped().clone(),
                        file: path.clone(),
                        origin,
                        order: self.order,
                        applies,
                        component: self.component.clone(),
                    });
                }
                // The Office theme (SPEC §11.2), compiled with the
                // cascade.
                StyleItem::Export(_) => {
                    self.order += 1;
                    self.exports.push(Pending {
                        node: item.to_untyped().clone(),
                        file: path.clone(),
                        origin,
                        order: self.order,
                        applies,
                        component: self.component.clone(),
                    });
                }
            }
        }
    }

    /// The origin of an overlay's rules, and whether the overlay applies to
    /// the build. Reports scopes that name no declared variant or no
    /// target. An overlay in a component's default stylesheet keeps its
    /// origin (SPEC §3.2), so a project's rules still win over it, and may
    /// name variants the project does not declare: they do not match. So
    /// may a package's sheet that the project lists.
    fn overlay(&self, overlay: ast::Overlay<'_>, outer: Origin) -> (Origin, bool) {
        let mut origin = outer;
        let component = self.component.is_some();
        let raises = outer != Origin::ComponentDefault;
        let mut matches = true;
        for scope in overlay.scopes() {
            let names: Vec<_> = scope.names().collect();
            match scope.kind() {
                "variant" => {
                    if raises {
                        origin = origin.max(Origin::Variant);
                    }
                    // A component's own sheet may test what the project does
                    // not declare: it does not match.
                    if !component {
                        for test in scope.tests() {
                            let ast::ScopeTest::Switches(tests) = test else {
                                continue;
                            };
                            for test in tests {
                                report_switch(self.db, self.project, test);
                            }
                        }
                    }
                    matches &= condition::scope_applies(
                        condition::values(self.db, self.project, self.variant.clone()),
                        self.variant.as_ref(),
                        scope,
                    );
                    for name in names {
                        let declared = self
                            .manifest
                            .variants
                            .iter()
                            .any(|v| v.name.v.as_str() == name.get());
                        if !declared && !component {
                            diag::report(
                                self.db,
                                Diagnostic::error(
                                    name.span(),
                                    eco_format!("no variant `{}` is declared", name.get()),
                                )
                                .with_hint(
                                    "variants are declared as `[variants.<name>]` in folio.toml",
                                ),
                            );
                        }
                    }
                }
                "target" => {
                    if raises {
                        origin = origin.max(Origin::Target);
                    }
                    let mut any = false;
                    for name in names {
                        match Target::from_name(name.get()) {
                            Some(target) => any |= Some(target) == self.target,
                            None => diag::report(
                                self.db,
                                Diagnostic::error(
                                    name.span(),
                                    eco_format!("unknown target `{}`", name.get()),
                                )
                                .with_hint("the targets are `pdf`, `docx`, `pptx` and `live`"),
                            ),
                        }
                    }
                    matches &= any;
                }
                // A syntax error, reported by the parser.
                _ => matches = false,
            }
        }
        (origin, matches)
    }
}

/// Reports a test of a switch, or of a value of one, that the project does
/// not declare.
fn report_switch(db: &dyn Db, project: Project, test: ast::AttrSelector<'_>) {
    let declared = condition::declared(db, project);
    let word = test.word();
    if let Some((message, hint)) =
        condition::undeclared(declared, test.field().get(), word.as_deref())
    {
        diag::report(
            db,
            Diagnostic::error(test.to_untyped().span(), message).with_hint(hint),
        );
    }
}

/// The error at an import of a package's file (`@school/theme/x.fsty`):
/// the manifest lists a package's stylesheets, and no import reads them
/// (D-2046-1).
fn package_import(path: ast::Str<'_>) -> Diagnostic {
    Diagnostic::error(
        path.to_untyped().span(),
        eco_format!(
            "`{}` is a file of a package, which a stylesheet cannot import",
            path.get()
        ),
    )
    .with_hint(
        "a package's default stylesheet is read without an import; list an optional one in the \
         `styles` of the project or of a variant, in folio.toml",
    )
}

/// The project file an import names, if it names one: `@` paths name
/// packages, whose files no import reads ([`package_import`]).
fn import_path(path: &ProjectPath, import: ast::StyleImport<'_>) -> Option<ProjectPath> {
    let target = import.path()?.get();
    if target.starts_with('@') {
        return None;
    }
    path.join(&target)
}

/// The files a stylesheet imports, in source order. An import stands at the
/// top level (SPEC §5.1): the parser makes one in an overlay block a syntax
/// error, so the blocks are not searched.
fn collect_imports<'a>(
    path: &ProjectPath,
    items: impl Iterator<Item = StyleItem<'a>>,
    out: &mut Vec<ProjectPath>,
) {
    out.extend(items.filter_map(|item| match item {
        StyleItem::Import(import) => import_path(path, import),
        _ => None,
    }));
}

/// The names of slots and content fields of the elements in use: a
/// selector can name them as parts (`example > solution`).
fn part_names(host: Option<&ComponentHost>) -> BTreeSet<Name> {
    let mut out = BTreeSet::new();
    let schemas = builtins().iter().map(|b| &b.schema).chain(
        host.into_iter()
            .flat_map(|h| h.components())
            .flat_map(|c| &c.declarations.elements),
    );
    for schema in schemas {
        for field in &schema.fields {
            if field.ty == FieldType::Content {
                out.insert(field.name.clone());
            }
        }
        if let Body::Slots(slots) = &schema.body {
            out.extend(slots.iter().map(|s| s.name.clone()));
        }
    }
    // The parts render templates make (SPEC §5.3).
    out.extend(TEMPLATE_PARTS.iter().filter_map(|name| Name::new(name)));
    // A page's header and footer (SPEC §7.1).
    // Their items and pieces are parts only in selectors that start at
    // `page` (D-1331-1, `Compile::is_part`).
    out.extend(FURNITURE.iter().filter_map(|name| Name::new(name)));
    // A page's backdrop (SPEC §7.1).
    out.extend(Name::new(super::BACKDROP_PART));
    // An axis's ticks (SPEC §9.1), what stands for a missing image (§7.2),
    // an element's marker (§4.5) and its trailer (§5.1).
    out.extend(
        [
            super::MARKER_PART,
            super::TRAILER_PART,
            super::TICK_PART,
            super::MINOR_TICK_PART,
            super::PLACEHOLDER_PART,
        ]
        .iter()
        .filter_map(|name| Name::new(name)),
    );
    out
}

/// What compiling one rule gives.
#[derive(Default)]
pub(super) struct Compiled {
    pub(super) rules: Vec<Rule>,
    pub(super) steps: Vec<StepRule>,
    pub(super) states: Vec<StateRule>,
}

impl Compiled {
    /// What kind of rule this is, if of one that cannot set a token: a
    /// token is set for the subtree of the elements a rule matches, and
    /// pages, steps and component states are no subtree (D-1636-1).
    fn without_subtree(&self) -> Option<&'static str> {
        let page = |r: &Rule| r.selector.subject().name == Some(NodeName::Page);
        if !self.steps.is_empty() {
            Some("a `:step` rule")
        } else if !self.states.is_empty() {
            Some("a rule on component states")
        } else if self.rules.iter().any(page) {
            Some("a page rule")
        } else {
            None
        }
    }
}

/// The kind of rule that applies to elements only on some steps or in
/// some states, which a graphic generator's drawing cannot follow.
#[derive(Debug, Clone, Copy)]
enum Dynamic {
    /// A `:step` rule.
    Step,
    /// A rule on component states.
    State,
}

/// Compiles rules.
pub(super) struct Compiler<'a> {
    pub(super) db: &'a dyn Db,
    pub(super) host: Option<&'a ComponentHost>,
    pub(super) properties: &'a Properties,
    pub(super) parts: &'a BTreeSet<Name>,
    pub(super) values: ValuesCx<'a>,
    /// Whether the rule being compiled applies to the build: the warnings
    /// that a feature is not implemented yet are given only then. For a
    /// slide master, also whether the build lays slides out (PDF, live),
    /// the only builds its warnings concern (#902).
    pub(super) applies: Cell<bool>,
    /// The namespace of the component whose default stylesheet holds the
    /// rule being compiled: its unqualified names resolve there first, then
    /// to the built-in ones, never through the lockfile (SPEC §3.2).
    pub(super) own: RefCell<Option<Name>>,
    /// Whether the selector being compiled starts at `page`, where the
    /// items and pieces of headers and footers are parts (D-1331-1).
    pub(super) in_page: Cell<bool>,
    /// The component's text whose rules or template are being compiled:
    /// its default stylesheet or one of its render templates, which what
    /// is reported about them names (#386, #777).
    pub(super) sheet: RefCell<Option<ComponentText>>,
    /// The properties of groups no target reads that have been reported:
    /// each is reported once ([`by_group`]).
    pub(super) reported: RefCell<BTreeSet<QualifiedName>>,
    /// The elements whose `width` a declaration was reported at
    /// ([`Cascade::width_reported`]).
    pub(super) width_reported: RefCell<BTreeSet<QualifiedName>>,
    /// The properties and elements whose own declarations were reported
    /// as inapplicable ([`Self::lint_inapplicable_to`]): each pair once per
    /// build, however many instances repeat it.
    pub(super) overrides_reported: RefCell<BTreeSet<(QualifiedName, QualifiedName)>>,
    /// The diagnostics given once per build, with what each is given once
    /// for, held for the caller to report instead of reported, when held
    /// ([`Self::hold_once`]): the style walk styles some blocks by queries
    /// of their own, each with its own compiler, and reports the first of
    /// each across the document.
    pub(super) held: RefCell<Option<Vec<(Once, Diagnostic)>>>,
    /// The tokens each rule compiled sets for a subtree, by the rule's
    /// span ([`Cascade::scoped_tokens`]).
    pub(super) scoped_tokens: RefCell<HashMap<Span, EcoVec<ScopedToken>>>,
    /// The declarations compiled whose values use tokens
    /// ([`Cascade::token_uses`]).
    pub(super) token_uses: RefCell<HashMap<UseKey, TokenUse>>,
    /// The place in source order of the rule whose declarations are being
    /// compiled, which tells apart declarations of component sheets that
    /// share a span ([`use_key`]).
    pub(super) rule_order: Cell<Option<u32>>,
    /// Whether nothing is reported: a declaration compiled again at an
    /// element whose subtree sets tokens, whose errors its compilation for
    /// the whole build reports (D-1636-1).
    pub(super) quiet: Cell<bool>,
}

/// What a diagnostic given once per build is given once for.
#[derive(Debug, Clone, Eq, PartialEq, Hash)]
pub(super) enum Once {
    /// A property of a group no target reads ([`Compiler::lint_not_implemented`]).
    NotImplemented(QualifiedName),
    /// A property an element's own declaration cannot apply to
    /// ([`Compiler::lint_inapplicable_to`]): the property and the element.
    Inapplicable(QualifiedName, QualifiedName),
    /// A template asked for by a name no template of the element has: the
    /// element and the name.
    UnknownTemplate(QualifiedName, EcoString),
}

impl<'a> Compiler<'a> {
    /// A compiler that has compiled nothing yet, for rules that apply and
    /// stand in no component's sheet.
    pub(super) fn new(
        values: ValuesCx<'a>,
        host: Option<&'a ComponentHost>,
        properties: &'a Properties,
        parts: &'a BTreeSet<Name>,
    ) -> Self {
        Self {
            db: values.db,
            host,
            properties,
            parts,
            values,
            applies: Cell::new(true),
            own: RefCell::default(),
            in_page: Cell::new(false),
            sheet: RefCell::default(),
            reported: RefCell::default(),
            width_reported: RefCell::default(),
            overrides_reported: RefCell::default(),
            held: RefCell::default(),
            scoped_tokens: RefCell::default(),
            token_uses: RefCell::default(),
            rule_order: Cell::new(None),
            quiet: Cell::new(false),
        }
    }

    /// A compiler for rules compiled after the cascade: scoped rules in
    /// content.
    pub(super) fn for_cascade(
        db: &'a dyn Db,
        project: Project,
        cascade: &'a Cascade,
        tokens: &'a Tokens,
    ) -> Self {
        let values = ValuesCx {
            db,
            project,
            tokens,
        };
        let host = component_host(db, project).as_ref();
        Self {
            reported: RefCell::new(cascade.reported.clone()),
            width_reported: RefCell::new(cascade.width_reported.clone()),
            ..Self::new(values, host, &cascade.properties, &cascade.parts)
        }
    }

    /// The values of a gathered item, with the compiler made ready for it:
    /// its names resolve in the component whose sheet holds it (#386).
    fn enter(&self, pending: &Pending) -> Values<'a> {
        let sheet = pending
            .component
            .as_ref()
            .and_then(|namespace| ComponentText::sheet(self.host?, namespace));
        *self.own.borrow_mut() = pending.component.clone();
        *self.sheet.borrow_mut() = sheet.clone();
        Values::new(self.values, pending.file.clone())
            .applying(pending.applies)
            .in_sheet(sheet)
    }

    /// Makes the compiler ready again for rules in no component's sheet.
    fn leave(&self) {
        *self.own.borrow_mut() = None;
        *self.sheet.borrow_mut() = None;
        self.applies.set(true);
    }

    /// Compiles the gathered rules, with the tokens they set, and gives
    /// those that apply to the build. The others are compiled too, so that
    /// their errors are reported.
    fn compile_rules(&self, gathered: &[Pending]) -> Compiled {
        let mut out = Compiled::default();
        for pending in gathered {
            let rule = pending
                .node
                .cast::<ast::StyleRule<'_>>()
                .expect("a style rule");
            let values = self.enter(pending);
            self.applies.set(pending.applies);
            let compiled = self.compile_rule(
                &values,
                rule.selectors(),
                rule.declarations(),
                pending.origin,
                pending.order,
                rule.span(),
            );
            if let Some(what) = compiled.without_subtree() {
                self.report_set_tokens(rule, what);
            } else if pending.applies {
                self.scope_tokens(rule.span(), rule.tokens(), &values);
            } else {
                for token in rule.tokens() {
                    values.clone().applying(false).token_value(token);
                }
            }
            if pending.applies {
                self.lint_rule(&compiled);
                out.rules.extend(compiled.rules);
                out.steps.extend(compiled.steps);
                out.states.extend(compiled.states);
            }
        }
        out
    }

    /// Reports the tokens that a rule sets where it cannot: `what` names
    /// the kind of rule.
    fn report_set_tokens(&self, rule: ast::StyleRule<'_>, what: &str) {
        for token in rule.tokens() {
            self.report(
                Diagnostic::error(
                    token.name().span(),
                    eco_format!("{what} cannot set a token"),
                )
                .with_hint(
                    "write the property's value in this rule, or set the token in a rule \
                     on the elements whose subtree takes it",
                ),
            );
        }
    }

    /// Compiles the gathered slide masters and layouts (SPEC §11.3) and
    /// gives those that apply to the build. The others are compiled too,
    /// so that their errors are reported.
    fn compile_slides(&self, gathered: &[Pending], target: Target) -> PendingSlides {
        let mut slides = PendingSlides::default();
        // What a slide master sets beyond its pages' properties, its footer
        // and its text styles is not shown on the slides Folio lays out yet,
        // so it is warned of in PDF and live builds; the PowerPoint writer
        // shows it, and Word has no slides, so a PPTX or DOCX build is not
        // warned (#902).
        let lays_out = matches!(target, Target::Pdf | Target::Live);
        for pending in gathered {
            let values = self.enter(pending);
            self.applies.set(pending.applies && lays_out);
            if let Some(master) = pending.node.cast::<ast::SlideMaster<'_>>() {
                if let Some(master) = self.slide_master(&values, master, lays_out)
                    && pending.applies
                {
                    slides.masters.push((master, pending.origin, pending.order));
                }
            } else if let Some(layout) = pending.node.cast::<ast::SlideLayout<'_>>()
                && let Some(layout) = self.slide_layout(&values, layout)
                && pending.applies
            {
                slides.layouts.push((layout, pending.origin));
            }
        }
        self.applies.set(true);
        slides.replaced()
    }

    /// Compiles the gathered `@export` blocks into the Office theme (SPEC
    /// §11.2): each block's mappings in cascade order, a later one winning.
    /// Those of other variants and targets are compiled too, so that their
    /// errors are reported.
    fn compile_theme(&self, gathered: &[Pending]) -> super::ExportTheme {
        let mut theme = super::ExportTheme::default();
        let mut exports: Vec<&Pending> = gathered.iter().collect();
        exports.sort_by_key(|p| (p.origin, p.order));
        for pending in exports {
            let values = self.enter(pending);
            let Some(block) = pending.node.cast::<ast::ExportBlock<'_>>() else {
                continue;
            };
            let mut own = super::ExportTheme::default();
            self.export_block(&values, block, pending.applies, &mut own);
            if !pending.applies {
                continue;
            }
            for (slot, color) in own.colors.iter() {
                theme.set_color(slot, *color);
            }
            if own.major_font.is_some() {
                theme.major_font = own.major_font;
            }
            if own.minor_font.is_some() {
                theme.minor_font = own.minor_font;
            }
        }
        theme
    }

    /// Compiles the gathered `render` blocks (SPEC §5.3) and the default
    /// templates of the components in use, and gives those that apply to
    /// the build.
    fn compile_templates(&self, gathered: &[Pending]) -> Templates {
        let mut out = Templates::default();
        for pending in gathered {
            let render = pending
                .node
                .cast::<ast::RenderBlock<'_>>()
                .expect("a render block");
            let values = self.enter(pending);
            self.applies.set(pending.applies);
            let compiled = self.compile_template(
                &values,
                render,
                (pending.origin, pending.order),
                pending.applies,
            );
            if pending.applies
                && let Some(compiled) = compiled
            {
                out.add(compiled, render, &pending.file);
            }
        }
        // The components' default templates, through the Templates extension
        // point (SPEC §3.2): below every stylesheet, at the components'
        // origin.
        self.applies.set(true);
        for component_template in self.host.into_iter().flat_map(|h| h.templates()) {
            let render = component_template.render_block();
            // `render <namespace>.<element>`: the host qualifies the element.
            let namespace = render.element().next().and_then(|n| Name::new(n.get()));
            let path = ProjectPath::new(&format!(
                "folio-component-{}.fsty",
                namespace.as_ref().map_or("component", |n| n.as_str())
            ))
            .expect("a valid project path");
            let text = Some(ComponentText::Template(component_template.clone()));
            *self.own.borrow_mut() = namespace;
            *self.sheet.borrow_mut() = text.clone();
            let values = Values::new(self.values, path).in_sheet(text);
            let compiled =
                self.compile_template(&values, render, (Origin::ComponentDefault, 0), true);
            if let Some(compiled) = compiled {
                out.add(compiled, render, &values.file);
            }
        }
        self.leave();
        out
    }

    /// Records the tokens a rule at `span` sets for the subtree of what it
    /// matches (D-1636-1). A token the build does not define is an error,
    /// as a use of it is: a rule sets a token's value for a subtree, and
    /// the stylesheets give its value everywhere else.
    pub(super) fn scope_tokens<'s>(
        &self,
        span: Span,
        tokens: impl Iterator<Item = ast::TokenDecl<'s>>,
        values: &Values<'_>,
    ) {
        let mut out = EcoVec::new();
        for token in tokens {
            if token.to_untyped().diagnosis().errors {
                continue;
            }
            let name: EcoString = token.name().get().into();
            if !values.tokens.defines(values, &name) {
                self.report(Diagnostic::error(
                    token.name().span(),
                    eco_format!("unknown token `${name}`"),
                ).with_hint(eco_format!(
                    "define `${name}` at the top level of a stylesheet: a rule sets its value \
                     for what it matches, and the definition gives it everywhere else"
                )));
                continue;
            }
            // Checked once for the whole build, where its errors are
            // reported; the style walk evaluates it again at each element.
            values.token_value(token);
            out.push(ScopedToken {
                name,
                node: token.to_untyped().clone(),
                file: values.file.clone(),
            });
        }
        if !out.is_empty() {
            self.scoped_tokens.borrow_mut().insert(span, out);
        }
    }

    /// Holds the diagnostics given once per build from now on, for
    /// [`Self::take_held`], instead of reporting them.
    pub(super) fn hold_once(&self) {
        self.held.borrow_mut().get_or_insert_with(Vec::new);
    }

    /// The diagnostics held ([`Self::hold_once`]), in the order they were
    /// given.
    pub(super) fn take_held(&self) -> Vec<(Once, Diagnostic)> {
        self.held
            .borrow_mut()
            .as_mut()
            .map(std::mem::take)
            .unwrap_or_default()
    }

    /// Reports a diagnostic given once per build for `once`, or holds it
    /// ([`Self::hold_once`]).
    pub(super) fn report_once(&self, once: Once, diagnostic: Diagnostic) {
        if self.quiet.get() {
            return;
        }
        let diagnostic = match &*self.sheet.borrow() {
            Some(text) => text.locate(diagnostic),
            None => diagnostic,
        };
        match &mut *self.held.borrow_mut() {
            Some(held) => held.push((once, diagnostic)),
            None => diag::report(self.db, diagnostic),
        }
    }

    /// Compiles a rule: one rule per selector, sharing the declarations.
    /// A selector with an error is left out, after it is reported. The
    /// warnings that a declaration has no effect are [`Self::lint_rule`]'s,
    /// which the caller runs once it knows that the rule applies.
    pub(super) fn compile_rule<'s>(
        &self,
        values: &Values<'_>,
        selectors: ast::SelectorList<'s>,
        declarations: impl Iterator<Item = ast::Declaration<'s>>,
        origin: Origin,
        order: u32,
        span: Span,
    ) -> Compiled {
        let before = self.rule_order.replace(Some(order));
        let declarations = self.declarations(values, declarations);
        self.rule_order.set(before);
        let mut out = Compiled::default();
        for selector in selectors.iter() {
            if selector.to_untyped().diagnosis().errors {
                continue;
            }
            let selector_span = selector.to_untyped().span();
            let Some((selector, steps, states)) = self.selector(values, selector) else {
                continue;
            };
            let rule = Rule {
                priority: Priority {
                    origin,
                    specificity: selector.specificity(),
                    order,
                },
                selector,
                declarations: declarations.clone(),
                span,
                selector_span,
            };
            if !states.is_empty() {
                if steps.is_some() {
                    self.error(
                        selector_span,
                        "a rule cannot name both steps and states; write a `:step` rule and a \
                         state rule",
                    );
                    continue;
                }
                let subject = rule.selector.steps.last();
                if let Some(NodeName::Part(part)) = subject.and_then(|(_, c)| c.name.as_ref())
                    && self.is_part(part)
                {
                    self.report(
                        Diagnostic::error(
                            selector_span,
                            eco_format!(
                                "a state rule restyles elements, and `{part}` is a part of one"
                            ),
                        )
                        .with_hint("restyle the element that holds it, or an element inside it"),
                    );
                    continue;
                }
                out.states.push(self.state_rule(rule, states));
                continue;
            }
            match steps {
                Some(steps) => {
                    // Steps are numbered before they are styled, so a step
                    // rule cannot reveal or give a step (SPEC §10.1); nor
                    // can it hide or show, which steps do themselves.
                    let mut rule = rule;
                    let numbering = [
                        ("reveal", super::builtin_id!("reveal")),
                        ("step", super::builtin_id!("step")),
                        ("visibility", super::builtin_id!("visibility")),
                        ("collect", super::builtin_id!("collect")),
                    ];
                    let numbers = |prop| numbering.iter().find(|(_, id)| *id == prop);
                    if rule.declarations.iter().any(|d| numbers(d.prop).is_some()) {
                        for decl in rule.declarations.iter() {
                            let Some((name, _)) = numbers(decl.prop) else {
                                continue;
                            };
                            self.report(
                                Diagnostic::error(
                                    decl.span,
                                    eco_format!("`{name}` cannot be set in a `:step` rule"),
                                )
                                .with_hint(match *name {
                                    // Office files and PDF leave out what
                                    // is hidden before their steps are
                                    // styled.
                                    "visibility" => "show and hide what a slide holds step by \
                                                     step with `#only`, `#uncover` or the \
                                                     `steps:` field"
                                        .into(),
                                    "collect" => "content is moved to its collection before \
                                                  `:step` rules apply; set `collect` in a rule \
                                                  without `:step`"
                                        .into(),
                                    _ => eco_format!(
                                        "steps are numbered before `:step` rules apply; set \
                                         `{name}` in a rule without `:step`"
                                    ),
                                }),
                            );
                        }
                        rule.declarations = rule
                            .declarations
                            .iter()
                            .filter(|d| numbers(d.prop).is_none())
                            .cloned()
                            .collect();
                    }
                    // A generator draws before Step styling, from the
                    // computed values of the properties it declares, so a
                    // step rule cannot set one (SPEC §3.2, D-1129-8, D-1131-2).
                    self.drop_generator_reads(&mut rule, Dynamic::Step);
                    out.steps.push(StepRule { rule, steps })
                }
                None => out.rules.push(rule),
            }
        }
        out
    }

    /// Makes a rule on component states (SPEC §3.2, §3.5): reports at its
    /// declaration each property that affects layout, each step effect,
    /// and each property a graphic generator reads, and leaves them out,
    /// so that a change of state only repaints. Each state counts in its
    /// specificity as a pseudo-class does.
    fn state_rule(&self, mut rule: Rule, states: AskedStates) -> StateRule {
        let state = |states: &AskedStates| {
            states
                .iter()
                .flat_map(|(_, names)| names)
                .map(|s| eco_format!(":{s}"))
                .collect::<EcoString>()
        };
        let step_effects = [
            super::builtin_id!("entrance"),
            super::builtin_id!("exit"),
            super::builtin_id!("emphasis-effect"),
            super::builtin_id!("transition"),
        ];
        let refused = |decl: &Decl| {
            self.properties.get(decl.prop).effect == Effect::Layout
                || step_effects.contains(&decl.prop)
        };
        if rule.declarations.iter().any(refused) {
            for decl in rule.declarations.iter().filter(|d| refused(d)) {
                let property = &self.properties.get(decl.prop).name;
                let diagnostic = if step_effects.contains(&decl.prop) {
                    Diagnostic::error(
                        decl.span,
                        eco_format!(
                            "`{property}` is the effect of a step, so it cannot be set in a \
                             state rule"
                        ),
                    )
                    .with_hint("the effect of a change of state is `state-effect`")
                } else {
                    Diagnostic::error(
                        decl.span,
                        eco_format!(
                            "`{property}` affects layout, so it cannot be set in a state rule"
                        ),
                    )
                    .with_hint(eco_format!(
                        "a change of state repaints without laying anything out again, so \
                         rules on `{}` may set paint properties and `state-effect` only; set \
                         `{property}` in a rule without the state",
                        state(&states)
                    ))
                };
                self.report(diagnostic);
            }
            rule.declarations = rule
                .declarations
                .iter()
                .filter(|d| !refused(d))
                .cloned()
                .collect();
        }
        self.drop_generator_reads(&mut rule, Dynamic::State);
        let count = states.iter().map(|(_, names)| names.len()).sum::<usize>();
        let count = u16::try_from(count).unwrap_or(u16::MAX);
        rule.priority.specificity.1 = rule.priority.specificity.1.saturating_add(count);
        StateRule { rule, states }
    }

    /// Reports, at each declaration of a `:step` rule, a property that a
    /// graphic generator declares it reads, and leaves it out of the rule
    /// (SPEC §3.2, D-1129-8, D-1131-2): a property of the generator's component
    /// wherever the rule sets it, and a property of the core where the
    /// rule styles an element of that component.
    fn drop_generator_reads(&self, rule: &mut Rule, kind: Dynamic) {
        let Some(host) = self.host else {
            return;
        };
        let subject = rule
            .selector
            .steps
            .last()
            .and_then(|(_, compound)| match &compound.name {
                Some(NodeName::Element(name)) => Some(name),
                _ => None,
            });
        let mut read = Vec::new();
        for component in host.components() {
            let namespace = component.manifest.namespace();
            for generator in &component.declarations.generators {
                for name in &generator.reads {
                    let own = QualifiedName::qualified(namespace.clone(), name.name.clone());
                    let (id, ours) = match &name.namespace {
                        Some(ns) => (self.properties.find(name), *ns == namespace),
                        None => match self.properties.find(&own) {
                            Some(id) => (Some(id), true),
                            None => (self.properties.find(name), false),
                        },
                    };
                    let Some(id) = id else {
                        continue;
                    };
                    let styled =
                        ours || subject.is_some_and(|s| s.namespace.as_ref() == Some(&namespace));
                    if styled {
                        read.push((id, generator.element.clone(), namespace.clone()));
                    }
                }
            }
        }
        if read.is_empty()
            || !rule
                .declarations
                .iter()
                .any(|d| read.iter().any(|r| r.0 == d.prop))
        {
            return;
        }
        for decl in rule.declarations.iter() {
            let Some((_, element, namespace)) = read.iter().find(|r| r.0 == decl.prop) else {
                continue;
            };
            let property = self.properties.get(decl.prop).name.clone();
            let (rule_kind, hint) = match kind {
                Dynamic::Step => (
                    "a `:step` rule",
                    "a generated drawing is drawn before `:step` rules apply; set it in a rule \
                     without `:step`, or show and hide what the drawing holds with steps",
                ),
                Dynamic::State => (
                    "a state rule",
                    "a generated drawing is drawn before state rules apply; set it in a rule \
                     without the state",
                ),
            };
            self.report(
                Diagnostic::error(
                    decl.span,
                    eco_format!(
                        "`{property}` cannot be set in {rule_kind}, as the generator of \
                         `{namespace}.{element}` reads it"
                    ),
                )
                .with_hint(hint),
            );
        }
        rule.declarations = rule
            .declarations
            .iter()
            .filter(|d| !read.iter().any(|r| r.0 == d.prop))
            .cloned()
            .collect();
    }

    /// Warns about the declarations of a compiled rule that set a property
    /// no stage reads yet. The cascade and the scoped rules in content call
    /// it only for a rule that applies to the build: a rule of another
    /// variant or target has no effect here anyway. Nothing is reported
    /// for a rule whose selectors were all ignored. Its selectors share
    /// the declarations.
    pub(super) fn lint_rule(&self, compiled: &Compiled) {
        let first = compiled
            .rules
            .first()
            .or_else(|| compiled.steps.first().map(|s| &s.rule))
            .or_else(|| compiled.states.first().map(|s| &s.rule));
        let Some(rule) = first else {
            return;
        };
        let selectors: Vec<&Selector> = compiled
            .rules
            .iter()
            .chain(compiled.steps.iter().map(|s| &s.rule))
            .chain(compiled.states.iter().map(|s| &s.rule))
            .map(|r| &r.selector)
            .collect();
        for decl in &rule.declarations {
            let property = self.properties.get(decl.prop);
            let value = decl.value.declared();
            // A declaration that cannot apply has no effect whether or not
            // a stage reads its property: one warning says so.
            if !self.lint_inapplicable(property, value, &selectors, decl.span) {
                self.lint_not_implemented(property, value, false, &|| decl.span);
            }
        }
    }

    /// Warns that a declaration of a rule cannot apply to what the rule's
    /// selectors match (SPEC §5.2, §7.9): a page property outside a `page`
    /// rule, another property in one, a block or extent property on an
    /// element that is always inline, and `width` on an element other than an image or a
    /// drawing (`#draw`, or one a component generates).
    /// Only a selector whose subject says enough is judged: `.note {
    /// page-size: A5; }` cannot match a page, but `.note { background: ..
    /// }` may match a block. A declaration of the initial value is not
    /// reported. Each kind of reason is one warning, naming every subject
    /// of the rule's selector list it holds for. Whether the declaration
    /// applies to none of the selectors, so has no effect at all.
    fn lint_inapplicable(
        &self,
        property: &Property,
        value: Option<&Declared>,
        selectors: &[&Selector],
        span: Span,
    ) -> bool {
        let applies = applies_to(property);
        if applies == Applies::Unjudged {
            return false;
        }
        let reasons: Vec<Option<Inapplicable>> = selectors
            .iter()
            .map(|selector| {
                // A core property, by its name; a component's by none.
                let name = match &property.name.namespace {
                    None => property.name.name.as_str(),
                    Some(_) => "",
                };
                self.inapplicable(applies, name, selector)
            })
            .collect();
        if reasons.iter().all(Option::is_none) || self.is_initial(property, value, false) {
            return false;
        }
        let all = reasons.iter().all(Option::is_some);
        // Merged by kind, the names in the order the selectors give them.
        let mut merged: Vec<Inapplicable> = Vec::new();
        for reason in reasons.into_iter().flatten() {
            match merged.iter_mut().find(|m| m.same_kind(&reason)) {
                Some(m) => m.merge(reason),
                None => merged.push(reason),
            }
        }
        for why in merged {
            // A subject that is the element's name alone covers every
            // instance: the text stage does not warn of them again. A
            // narrower one (`figure.wide`) leaves it to warn of the rest.
            if let Inapplicable::Width(_) = &why {
                let mut reported = self.width_reported.borrow_mut();
                for selector in selectors {
                    if let Some((_, subject)) = selector.steps.last()
                        && let Some(NodeName::Element(name)) = &subject.name
                        && subject.classes.is_empty()
                        && subject.label.is_none()
                        && subject.attrs.is_empty()
                        && subject.pseudos.is_empty()
                    {
                        reported.insert(name.clone());
                    }
                }
            }
            self.report(why.diagnostic(property, all, span));
        }
        all
    }

    /// [`Self::lint_inapplicable`] for a declaration an element makes for
    /// itself, as an `override` field or a layout hint (SPEC §5.4): judged
    /// by the instance, whose kind evaluation chose. A page property on an
    /// element and a block property on an inline instance are reported,
    /// once per build, property and element. Whether it cannot apply.
    pub(super) fn lint_inapplicable_to(
        &self,
        property: &Property,
        value: &Declared,
        element: &eval::Element,
        span: &dyn Fn() -> Span,
    ) -> bool {
        let name = &element.name;
        let why = match applies_to(property) {
            Applies::Pages | Applies::DocumentPages => {
                Inapplicable::OffPage(vec![eco_format!("`{name}`")])
            }
            Applies::Furniture => Inapplicable::OffFurniture(vec![eco_format!("`{name}`")]),
            Applies::Blocks if element.kind == folio_component::ElementKind::Inline => {
                Inapplicable::Inline(vec![name.clone()])
            }
            // `width` on an element is the text stage's to report, once
            // per build and element (`crate::text`).
            _ => return false,
        };
        if self.is_initial(property, Some(value), true) {
            return false;
        }
        if self
            .overrides_reported
            .borrow_mut()
            .insert((property.name.clone(), name.clone()))
        {
            self.report_once(
                Once::Inapplicable(property.name.clone(), name.clone()),
                why.diagnostic(property, true, span()),
            );
        }
        true
    }

    /// Why a property cannot apply to what a selector matches, if it cannot.
    fn inapplicable(
        &self,
        applies: Applies,
        property: &str,
        selector: &Selector,
    ) -> Option<Inapplicable> {
        let (_, subject) = selector.steps.last()?;
        let page = subject.name == Some(NodeName::Page);
        // A compound selector with `page` in it was left out (`selector`).
        if page {
            return match applies {
                Applies::Pages | Applies::Anywhere | Applies::Furniture => None,
                // Read from the `page` rule of every page (SPEC §7.1).
                Applies::DocumentPages if subject.tells_pages_apart() => {
                    Some(Inapplicable::SomePages)
                }
                Applies::DocumentPages => None,
                _ => Some(Inapplicable::OnPage),
            };
        }
        // A page's header and footer take `content`, the text and paragraph
        // properties and `extend` (D-2051-1); their boxes are not drawn.
        if is_furniture(&selector.steps)
            && matches!(
                applies,
                Applies::Blocks | Applies::Width | Applies::ImageFit | Applies::Boxes
            )
            && !(matches!(applies, Applies::Blocks | Applies::Boxes)
                && is_furniture_piece(&selector.steps)
                && PIECE_BOX.contains(&property))
            && !(property == "extend" && selector.steps.len() == 2)
        {
            return Some(Inapplicable::Furniture);
        }
        // A marker is text at the start of its element's first line (SPEC
        // §4.5), unless an element has a part of its own so named.
        if matches!(&subject.name, Some(NodeName::Part(name)) if name.as_str() == super::MARKER_PART)
            && matches!(
                applies,
                Applies::Blocks | Applies::Width | Applies::ImageFit | Applies::Boxes
            )
            && !self.has_field(super::MARKER_PART)
        {
            return Some(Inapplicable::Marker);
        }
        match applies {
            Applies::Furniture if is_furniture(&selector.steps) => None,
            Applies::Furniture => Some(Inapplicable::OffFurniture(vec![describe(subject)])),
            // So does `:not(:first)`, for some pages.
            Applies::DocumentPages
                if selector.matches(&[&page_view()]) && subject.tells_pages_apart() =>
            {
                Some(Inapplicable::SomePages)
            }
            // A selector that matches the page's view, as `[level!=1]`
            // does, sets the page.
            Applies::Pages | Applies::DocumentPages => (!selector.matches(&[&page_view()]))
                .then(|| Inapplicable::OffPage(vec![describe(subject)])),
            Applies::Blocks => match &subject.name {
                Some(NodeName::Element(element)) if self.always_inline(element) => {
                    Some(Inapplicable::Inline(vec![element.clone()]))
                }
                _ => None,
            },
            // `width` sizes blocks (D-1632-1), images and drawings: `#draw`,
            // and the drawings a component generates, such as a plot (SPEC
            // §9.2, §13.3); and the picture of a slide in a handout (§10.4).
            // An inline element that draws neither takes none.
            Applies::Width => match &subject.name {
                Some(NodeName::Element(element))
                    if self.always_inline(element)
                        && !(element.namespace.is_none()
                            && matches!(
                                element.name.as_str(),
                                "image" | "icon" | "draw" | "slide"
                            ))
                        && !self.generates_drawing(element) =>
                {
                    Some(Inapplicable::Width(vec![element.clone()]))
                }
                _ => None,
            },
            Applies::ImageFit => match &subject.name {
                Some(NodeName::Element(element))
                    if !(element.namespace.is_none() && element.name.as_str() == "image") =>
                {
                    Some(Inapplicable::NotImage(vec![element.clone()]))
                }
                _ => None,
            },
            Applies::Elements | Applies::Boxes | Applies::Anywhere | Applies::Unjudged => None,
        }
    }

    /// Whether an element of a component has a field or slot `name`.
    fn has_field(&self, name: &str) -> bool {
        self.host.is_some_and(|host| {
            let mut schemas = host
                .components()
                .flat_map(|component| &component.declarations.elements);
            schemas.any(|schema| {
                schema
                    .fields
                    .iter()
                    .any(|field| field.name.as_str() == name)
                    || matches!(&schema.body, Body::Slots(slots)
                        if slots.iter().any(|slot| slot.name.as_str() == name))
            })
        })
    }

    /// Whether a component generates a drawing for an element, as the plot
    /// component does for `plot`: the text stage sizes it by `width` and
    /// `height` (SPEC §9.2, §13.3).
    fn generates_drawing(&self, element: &QualifiedName) -> bool {
        self.host.is_some_and(|host| host.generates(element))
    }

    /// Whether every instance of an element is inline, by its schema:
    /// `raw` and `math` are blocks as displays, and `styled`, `in-variant`
    /// and `except-variant` where they hold blocks (SPEC §4.3, §5.4, §6.2).
    fn always_inline(&self, element: &QualifiedName) -> bool {
        let kind = match &element.namespace {
            None => match builtin(element.name.as_str()) {
                Some(builtin) => builtin.schema.kind,
                None => return false,
            },
            Some(_) => match self.host.map(|h| h.element(element)) {
                Some(Ok(resolved)) => resolved.item.kind,
                _ => return false,
            },
        };
        kind == folio_component::ElementKind::Inline
            && !(element.namespace.is_none()
                && matches!(
                    element.name.as_str(),
                    "raw"
                        | "math"
                        | "styled"
                        | "in-variant"
                        | "except-variant"
                        | "only"
                        | "uncover"
                        | "alert"
                ))
    }

    /// Whether a declared value is not reported where it cannot apply: the
    /// property's initial value, which changes nothing wherever it stands,
    /// or a value that cannot be computed, which is not judged. `content`
    /// says whether it comes from content (see [`coerce`]). A value in `em`
    /// that is the initial value at one font size only is judged as set,
    /// and so is a render template.
    fn is_initial(&self, property: &Property, value: Option<&Declared>, content: bool) -> bool {
        match plain_value(property, value, content) {
            Plain::Value(value) => value == property.initial,
            Plain::Unknown => true,
            Plain::Set => false,
        }
    }

    /// Compiles declarations, leaving out those with errors.
    pub(super) fn declarations<'s>(
        &self,
        values: &Values<'_>,
        declarations: impl Iterator<Item = ast::Declaration<'s>>,
    ) -> EcoVec<Decl> {
        let mut out = EcoVec::new();
        for decl in declarations {
            let span = decl.to_untyped().span();
            // A syntax error is reported by the parser already.
            if decl.to_untyped().diagnosis().errors {
                continue;
            }
            let Some(prop) = self.property(decl) else {
                continue;
            };
            let property = self.properties.get(prop);
            let value = if property.ty == PropertyType::Template && !is_keyword_value(decl) {
                DeclValue::Template(decl.to_untyped().clone())
            } else {
                let mut drawn = false;
                let value = if property.name.namespace.is_none()
                    && property.name.name.as_str() == "docx-template"
                {
                    self.docx_template(values, decl)
                } else if property.name.namespace.is_none()
                    && property.name.name.as_str() == "content"
                {
                    values.content(decl).map(|(value, holds)| {
                        drawn = holds;
                        value
                    })
                } else {
                    values.declaration(decl)
                };
                let Some(value) = value else {
                    continue;
                };
                match check_property(&value, property, false) {
                    Err(message) => {
                        let mut diagnostic = Diagnostic::error(
                            span,
                            eco_format!("wrong value for `{}`: {message}", property.name),
                        );
                        if property.name.name.as_str() == "numbering" {
                            diagnostic = diagnostic.with_hint(
                                "`numbering` takes a pattern string, such as \"1.\", \"(a)\" or \"i\"",
                            );
                        }
                        self.report(diagnostic);
                        continue;
                    }
                    Ok(computed) => {
                        if let Some(message) = super::value::warning(property, &computed) {
                            self.report(Diagnostic::warning(span, message));
                        }
                    }
                }
                if property.name.namespace.is_none()
                    && property.name.name.as_str() == "show-only"
                    && let Some((message, hint)) = self.check_show_only(&value)
                {
                    let mut diagnostic = Diagnostic::error(
                        span,
                        eco_format!("wrong value for `show-only`: {message}"),
                    );
                    if let Some(hint) = hint {
                        diagnostic = diagnostic.with_hint(hint);
                    }
                    self.report(diagnostic);
                    continue;
                }
                if property.group == GroupId::ANIMATION
                    && property.name.namespace.is_none()
                    && let Ok(computed) = compute(&value, folio_component::Abs::pt(12.0))
                    && let Err(message) = crate::pipeline::steps::Effect::check(
                        property.name.name.as_str(),
                        &computed,
                    )
                {
                    self.report(Diagnostic::error(
                        span,
                        eco_format!("wrong value for `{}`: {message}", property.name),
                    ));
                    continue;
                }
                if let Some(message) = check_placeholder(property, &value) {
                    self.report(
                        Diagnostic::error(
                            span,
                            eco_format!("wrong value for `{}`: {message}", property.name),
                        )
                        .with_hint(
                            "write the text in quotes: `placeholder(\"See the mark scheme\")`",
                        ),
                    );
                    continue;
                }
                if has_token(decl.to_untyped()) {
                    self.token_uses.borrow_mut().insert(
                        use_key(span, self.rule_order.get()),
                        TokenUse {
                            node: decl.to_untyped().clone(),
                            file: values.file.clone(),
                            applies: values.applies,
                        },
                    );
                }
                match drawn {
                    true => DeclValue::Drawn(value, decl.to_untyped().clone()),
                    false => DeclValue::Value(value),
                }
            };
            out.push(Decl { prop, value, span });
        }
        out
    }

    /// Compiles an `@export` block (SPEC §11.2) into `theme`: `@export
    /// theme` maps the Office theme's colour slots and fonts, each a
    /// declaration whose value may use tokens. Another target, a name that
    /// is no slot and a value of the wrong kind are reported.
    pub(super) fn export_block(
        &self,
        values: &Values<'_>,
        block: ast::ExportBlock<'_>,
        applies: bool,
        theme: &mut super::ExportTheme,
    ) {
        let target = block.target();
        if target.get() != "theme" {
            self.warn(
                target.span(),
                eco_format!(
                    "`@export {}` exports nothing: Folio knows `@export theme`, which maps \
                     tokens to the Office theme",
                    target.get()
                ),
            );
            return;
        }
        // A value is checked where the block applies: another variant's or
        // target's tokens may give it another kind.
        let error = |span: Span, message: EcoString| {
            if applies {
                self.error(span, message);
            }
        };
        for decl in block.declarations() {
            if decl.to_untyped().diagnosis().errors {
                continue;
            }
            let span = decl.to_untyped().span();
            let name = decl.property().get();
            let slot = super::export::color_slot(name);
            let font = super::FONT_SLOTS
                .into_iter()
                .find(|f| f.eq_ignore_ascii_case(name));
            if decl.namespace().is_some() || (slot.is_none() && font.is_none()) {
                self.warn(
                    decl.property().span(),
                    eco_format!(
                        "`{name}` is no slot of the Office theme, so this declaration exports \
                         nothing; its slots are {}, `major-font` and `minor-font`",
                        super::COLOR_SLOTS
                            .iter()
                            .map(|s| eco_format!("`{s}`"))
                            .collect::<Vec<_>>()
                            .join(", ")
                    ),
                );
                continue;
            }
            let Some(declared) = values.declaration(decl) else {
                continue;
            };
            let value = match compute(&declared, folio_component::Abs::pt(12.0)) {
                Ok(value) => value,
                Err(message) => {
                    error(span, eco_format!("wrong value for `{name}`: {message}"));
                    continue;
                }
            };
            // A font chain names the theme's font first.
            let family = match &value {
                folio_component::Value::Str(family) => Some(family.clone()),
                folio_component::Value::Array(items) => match items.first() {
                    Some(folio_component::Value::Str(family)) => Some(family.clone()),
                    _ => None,
                },
                _ => None,
            };
            match (slot, value, family) {
                (Some(slot), folio_component::Value::Color(color), _) if color.a == 255 => {
                    theme.set_color(slot, color);
                }
                (Some(_), folio_component::Value::Color(_), _) => error(
                    span,
                    eco_format!("`{name}` of the Office theme takes an opaque colour"),
                ),
                (Some(_), _, _) => {
                    error(
                        span,
                        eco_format!("`{name}` of the Office theme takes a colour"),
                    );
                }
                (None, _, Some(family)) => match font {
                    Some("major-font") => theme.major_font = Some(family),
                    _ => theme.minor_font = Some(family),
                },
                (None, _, None) => error(
                    span,
                    eco_format!("`{name}` of the Office theme takes a font family, as a string"),
                ),
            }
        }
    }

    /// Compiles a slide master (SPEC §11.3): its `slide-size`, its own
    /// declarations, the declarations of its `title` and `body`
    /// placeholders, which style the slides' text, and its `footer`, where
    /// the build `lays_out` slides.
    pub(super) fn slide_master(
        &self,
        values: &Values<'_>,
        master: ast::SlideMaster<'_>,
        lays_out: bool,
    ) -> Option<SlideMaster> {
        let mut size = DEFAULT_SLIDE_SIZE;
        let mut sized = None;
        let mut template = None;
        let mut own = Vec::new();
        for decl in master.declarations() {
            let property = decl.property().get();
            if decl.namespace().is_some()
                || !matches!(property.as_str(), "slide-size" | "pptx-template")
            {
                own.push(decl);
                continue;
            }
            let span = decl.to_untyped().span();
            if decl.to_untyped().diagnosis().errors {
                continue;
            }
            let Some(declared) = values.declaration(decl) else {
                continue;
            };
            if property == "pptx-template" {
                template = self.pptx_template(values, &declared, span).or(template);
                continue;
            }
            match compute(&declared, folio_component::Abs::pt(12.0))
                .and_then(|v| checked_slide_size(&v))
            {
                Ok(found) => {
                    size = found;
                    sized = Some(span);
                }
                Err(message) => {
                    self.error(span, eco_format!("wrong value for `slide-size`: {message}"));
                }
            }
        }
        let declarations = self.declarations(values, own.into_iter());
        // The pages of the slides take its page properties and its
        // `background`; the rest is the Office writer's (SPEC §11.3).
        for decl in &declarations {
            let property = self.properties.get(decl.prop);
            if property.group != GroupId::PAGE
                && property.name.namespace.is_none()
                && property.name.name.as_str() != "background"
            {
                self.warn_not_yet(
                    decl.span,
                    eco_format!(
                        "`{}` of a slide master is not shown on PDF slides yet, so this \
                         declaration has no effect there",
                        property.name
                    ),
                );
            }
        }
        // Of two footers the later one's, as for the PowerPoint writer.
        let footer = (master.placeholders())
            .rfind(|rule| lays_out && rule.name().get() == "footer")
            .map(|rule| self.slide_footer(values, rule));
        let placeholders = master
            .placeholders()
            .filter_map(|rule| {
                let name = Name::new(rule.name().get())?;
                let text = matches!(name.as_str(), "title" | "body");
                let declarations = if text {
                    self.declarations(values, rule.declarations())
                } else {
                    if name.as_str() != "footer" {
                        self.warn_not_yet(
                            rule.name().span(),
                            eco_format!(
                                "the `{name}` placeholder of a slide master is not shown on \
                                 PDF slides yet"
                            ),
                        );
                    }
                    EcoVec::new()
                };
                Some(Placeholder {
                    name,
                    rule: rule.to_untyped().clone(),
                    declarations,
                })
            })
            .collect();
        Some(SlideMaster {
            name: master.name().get(),
            span: master.span(),
            size,
            sized,
            template,
            declarations,
            placeholders,
            footer,
        })
    }

    /// Compiles the `footer` of a slide master for the slides' pages (SPEC
    /// §11.3, D-2227-2): its text properties, and its `content`, which
    /// holds what a PowerPoint footer can; anything else is left out, with
    /// a warning.
    fn slide_footer(&self, values: &Values<'_>, rule: ast::PlaceholderRule<'_>) -> SlideFooter {
        let is_content = |decl: &ast::Declaration<'_>| {
            decl.namespace().is_none() && decl.property().get() == "content"
        };
        let mut declarations =
            self.declarations(values, rule.declarations().filter(|decl| !is_content(decl)));
        declarations.retain(|decl| {
            let property = self.properties.get(decl.prop);
            let text = matches!(
                applies_to(property),
                Applies::Elements | Applies::Anywhere | Applies::Unjudged
            );
            if !text {
                self.warn_not_yet(
                    decl.span,
                    eco_format!(
                        "the footer of a slide master takes `content` and the text properties, \
                         such as `font-size` and `color`, so `{}` has no effect on it",
                        property.name
                    ),
                );
            }
            text
        });
        let content = (rule.declarations())
            .rfind(|decl| !decl.to_untyped().diagnosis().errors && is_content(decl));
        let mut groups = content.map(|c| c.groups()).into_iter().flatten();
        let first = groups.next().unwrap_or_default();
        // `content: none` alone is no footer.
        let content = match first.as_slice() {
            [ast::Expr::None(_)] => None,
            _ => {
                for expr in groups.flatten() {
                    self.not_in_footer(expr.span());
                }
                let items = self.footer_content(values, &first);
                (!items.is_empty()).then_some(Declared::List(items))
            }
        };
        SlideFooter {
            declarations,
            content,
        }
    }

    /// What a slide master's footer shows of its `content`, the slide's
    /// number as `page-number()`.
    fn footer_content(&self, values: &Values<'_>, content: &[ast::Expr<'_>]) -> EcoVec<Declared> {
        let mut out = EcoVec::new();
        let number = Declared::Call(
            Name::new("page-number").expect("an identifier"),
            EcoVec::new(),
        );
        let is_text = |item: &Declared| matches!(item, Declared::Value(eval::Value::Str(_)));
        for &expr in content {
            let call = match expr {
                ast::Expr::Str(_) => {
                    out.extend(values.single(expr));
                    continue;
                }
                ast::Expr::FuncCall(call) => match call.callee() {
                    ast::Expr::Ident(name) => name.get().clone(),
                    _ => EcoString::new(),
                },
                _ => EcoString::new(),
            };
            match call.as_str() {
                "slide-number" | "page-number" if out.contains(&number) => {
                    // The words that went with it go with it.
                    while out.last().is_some_and(is_text) {
                        out.pop();
                    }
                    self.warn_not_yet(
                        expr.span(),
                        "the footer of a slide master shows the slide's number once, so this \
                         second one, and the text between the two, are left out of it",
                    );
                }
                "slide-number" | "page-number" => out.push(number.clone()),
                "page-count" | "section-number" | "section-count" | "field" => {
                    out.extend(values.single(expr));
                }
                _ => self.not_in_footer(expr.span()),
            }
        }
        out
    }

    /// Warns of what a slide master's footer cannot show.
    fn not_in_footer(&self, span: Span) {
        self.warn_not_yet(
            span,
            "the footer of a slide master shows text, `field(doc.<name>)`, \
             `field(slide.<name>)`, `slide-number()`, `page-count()`, `section-number()` and \
             `section-count()`, so this is left out of it",
        );
    }

    /// The PowerPoint template a slide master names (SPEC §11.3, D-903-1):
    /// `pptx-template: "school.potx"`, a path relative to the stylesheet
    /// that must stay inside the project, as an import's does. `None`, with
    /// an error at the declaration, for anything else.
    fn pptx_template(
        &self,
        values: &Values<'_>,
        declared: &Declared,
        span: Span,
    ) -> Option<PptxTemplate> {
        let Declared::Value(eval::Value::Str(text)) = declared else {
            self.error(
                span,
                "wrong value for `pptx-template`: it takes the path of a `.potx` file, as a string",
            );
            return None;
        };
        let Some(path) = values.file.join(text) else {
            self.error(
                span,
                eco_format!("`pptx-template`: `{text}` is not a file of the project"),
            );
            return None;
        };
        Some(PptxTemplate { path, span })
    }

    /// The value of a `docx-template` declaration (SPEC §11.2, D-111-1):
    /// `none`, or the path of a `.dotx` file relative to the stylesheet,
    /// which must stay inside the project, as an import's does. The value
    /// is the path in the project, so that the DOCX writer finds the file
    /// whichever stylesheet named it.
    fn docx_template(&self, values: &Values<'_>, decl: ast::Declaration<'_>) -> Option<Declared> {
        let span = decl.to_untyped().span();
        match values.declaration(decl)? {
            Declared::Value(eval::Value::Str(text)) => match values.file.join(&text) {
                Some(path) => Some(Declared::Value(eval::Value::Str(path.as_str().into()))),
                None => {
                    self.error(
                        span,
                        eco_format!("`docx-template`: `{text}` is not a file of the project"),
                    );
                    None
                }
            },
            none @ Declared::Value(eval::Value::None) => Some(none),
            _ => {
                self.error(
                    span,
                    "wrong value for `docx-template`: it takes the path of a `.dotx` file, \
                     as a string, or `none`",
                );
                None
            }
        }
    }

    /// Compiles a slide layout (SPEC §11.3): an area for each placeholder,
    /// `title: area(5%, 5%, 90%, 15%)`, its left and top edges, width and
    /// height as percentages of the slide's width and height, and
    /// `align-areas`, where those that share a top stand (D-2059-1).
    pub(super) fn slide_layout(
        &self,
        values: &Values<'_>,
        layout: ast::SlideLayout<'_>,
    ) -> Option<SlideLayout> {
        let mut areas = EcoVec::new();
        let mut align_areas = None;
        let mut aligned_at = None;
        for decl in layout.declarations() {
            if decl.to_untyped().diagnosis().errors {
                continue;
            }
            let span = decl.to_untyped().span();
            let Some(name) = Name::new(decl.property().get()) else {
                continue;
            };
            let Some(declared) = values.declaration(decl) else {
                continue;
            };
            if name.as_str() == ALIGN_AREAS {
                let value = compute(&declared, folio_component::Abs::pt(12.0)).ok();
                let auto = matches!(value, Some(folio_component::Value::Auto));
                align_areas = value.as_ref().and_then(AlignContent::of_value);
                aligned_at = align_areas.map(|_| span);
                if !auto && align_areas.is_none() {
                    self.error(
                        span,
                        "wrong value for `align-areas`: it takes `auto`, `start`, `center` or \
                         `end`",
                    );
                }
                continue;
            }
            let fraction = |v: &folio_component::Value| match v {
                folio_component::Value::Ratio(r) => Some(r.get()),
                _ => None,
            };
            let parts = match compute(&declared, folio_component::Abs::pt(12.0)) {
                Ok(folio_component::Value::Call(f, args)) if f.as_str() == "area" => args
                    .iter()
                    .map(fraction)
                    .collect::<Option<Vec<f64>>>()
                    .filter(|parts| parts.len() == 4),
                _ => None,
            };
            let fits = |p: &[f64]| {
                const SLACK: f64 = 1e-9;
                p.iter().all(|v| v.is_finite())
                    && p[0] >= 0.0
                    && p[1] >= 0.0
                    && p[2] > 0.0
                    && p[3] > 0.0
                    && p[0] + p[2] <= 1.0 + SLACK
                    && p[1] + p[3] <= 1.0 + SLACK
            };
            match parts {
                Some(p) if fits(&p) => areas.push(Area {
                    name,
                    span,
                    x: folio_component::Scalar::new(p[0]),
                    y: folio_component::Scalar::new(p[1]),
                    width: folio_component::Scalar::new(p[2]),
                    height: folio_component::Scalar::new(p[3]),
                    align: None,
                }),
                Some(_) => self.error(
                    span,
                    "an area lies on its slide: its edges are at 0% to 100%",
                ),
                None => self.report(
                    Diagnostic::error(span, eco_format!("wrong value for the area `{name}`"))
                        .with_hint(
                            "an area is written `area(x, y, width, height)`, each a percentage \
                             of the slide's width or height, such as `area(5%, 5%, 90%, 15%)`",
                        ),
                ),
            }
        }
        for rule in layout.rules() {
            self.area_rule(values, rule, &mut areas);
        }
        let layout = SlideLayout {
            name: layout.name().get(),
            span: layout.span(),
            areas,
            align_areas,
        };
        if let Some(span) = aligned_at
            && !layout.has_rows()
        {
            self.report(
                Diagnostic::warning(
                    span,
                    "`align-areas` does nothing here: no areas it could place share a top",
                )
                .with_hint(
                    "it places areas whose second value is the same, `area(x, y, width, \
                     height)`, without `title` and those with a rule of their own",
                ),
            );
        }
        Some(layout)
    }

    /// Compiles the rule of an area of a slide layout, `timer {
    /// align-content: center; }`, into the last of `areas` of its name (SPEC
    /// §11.3, D-1640-1): `align-content`, where the area's content stands in
    /// it. What it holds is styled by rules on its elements.
    fn area_rule(
        &self,
        values: &Values<'_>,
        rule: ast::PlaceholderRule<'_>,
        areas: &mut EcoVec<Area>,
    ) {
        let name = rule.name().get();
        let align = crate::style::builtin_id_of("align-content");
        let mut found = None;
        for decl in &self.declarations(values, rule.declarations()) {
            if decl.prop != align {
                self.report(
                    Diagnostic::error(
                        decl.span,
                        "the rule of a slide layout's area sets `align-content` only",
                    )
                    .with_hint(
                        "style what stands in the area by a rule on its elements, or on \
                         `slide`",
                    ),
                );
                continue;
            }
            if let DeclValue::Value(declared) = &decl.value
                && let Ok(value) = compute(declared, folio_component::Abs::pt(12.0))
            {
                found = AlignContent::of_value(&value);
            }
        }
        match areas
            .make_mut()
            .iter_mut()
            .rev()
            .find(|area| area.name.as_str() == name.as_str())
        {
            Some(area) => area.align = found,
            None => self.report(
                Diagnostic::warning(
                    rule.name().span(),
                    eco_format!("the slide layout has no area `{name}`, so this rule does nothing"),
                )
                .with_hint(eco_format!(
                    "give the layout the area: `{name}: area(x, y, width, height);`"
                )),
            ),
        }
    }

    /// Warns that a declaration sets a property no stage reads yet, so it
    /// has no effect: in a stylesheet, a scoped rule or an element's own
    /// fields alike. `content` says whether the value comes from content,
    /// which writes keywords as strings (see [`coerce`]). `span` gives
    /// where, worked out only when it is reported.
    pub(super) fn lint_not_implemented(
        &self,
        property: &Property,
        value: Option<&Declared>,
        content: bool,
        span: &dyn Fn() -> Span,
    ) {
        // Most properties are never reported: skip computing their values.
        if not_implemented(property, None).is_none() {
            return;
        }
        let plain = match plain_value(property, value, content) {
            Plain::Value(value) => Some(value),
            Plain::Set => None,
            // A value that cannot be computed at all is not judged.
            Plain::Unknown => return,
        };
        if let Some(feature) = not_implemented(property, plain.as_ref()) {
            let diagnostic = Diagnostic::warning(
                span(),
                eco_format!(
                    "`{}` is not implemented yet, so this declaration has no effect",
                    property.name
                ),
            )
            .with_hint(eco_format!("Folio does not do {feature} yet"));
            // A drawing, animation or slide property: once per build.
            if by_group(property).is_some() {
                if self.reported.borrow_mut().insert(property.name.clone()) {
                    self.report_once(Once::NotImplemented(property.name.clone()), diagnostic);
                }
                return;
            }
            self.report(diagnostic);
        }
    }

    /// Resolves the property of a declaration, reporting an unknown one.
    fn property(&self, decl: ast::Declaration<'_>) -> Option<PropId> {
        let ident = decl.property();
        let namespace = decl.namespace().map(|n| n.get().clone());
        self.resolve(namespace.as_deref(), ident.get(), &|| ident.span())
    }

    /// Resolves a property named in content, as a key of an `override`
    /// field or a layout hint: `space-before`, `multicol.columns`. `span`
    /// gives where, worked out only when a name is reported.
    pub(super) fn property_named(&self, text: &str, span: &dyn Fn() -> Span) -> Option<PropId> {
        match text.split_once('.') {
            Some((namespace, name)) => self.resolve(Some(namespace), name, span),
            None => self.resolve(None, text, span),
        }
    }

    /// Resolves a property name: built-in and office properties first,
    /// then those of components, through the lockfile's bindings for an
    /// unqualified name (SPEC §3.6). Reports a name that does not resolve.
    fn resolve(
        &self,
        namespace: Option<&str>,
        name: &str,
        span: &dyn Fn() -> Span,
    ) -> Option<PropId> {
        let written = match namespace {
            Some(namespace) => eco_format!("{namespace}.{name}"),
            None => name.into(),
        };
        let unknown = |hint: Option<EcoString>| {
            let mut diagnostic =
                Diagnostic::error(span(), eco_format!("unknown property `{written}`"));
            if let Some(hint) = hint {
                diagnostic = diagnostic.with_hint(hint);
            }
            self.report(diagnostic);
            None
        };
        let (Some(plain), namespace) = (Name::new(name), namespace.map(Name::new)) else {
            return unknown(None);
        };
        let namespace = match namespace {
            Some(Some(namespace)) => Some(namespace),
            Some(None) => return unknown(None),
            None => None,
        };
        let own = self.own.borrow().clone();
        if namespace.is_none()
            && let Some(own) = &own
        {
            let full = QualifiedName::qualified(own.clone(), plain.clone());
            if self.host.is_some_and(|h| h.property(&full).is_ok()) {
                return self.properties.find(&full);
            }
            // Then the built-in properties; never a lockfile binding.
            return match self
                .properties
                .find(&QualifiedName::unqualified(plain.clone()))
            {
                Some(id) => Some(id),
                None => unknown(confusable(name)),
            };
        }
        if namespace.is_none()
            && let Some(id) = self
                .properties
                .find(&QualifiedName::unqualified(plain.clone()))
        {
            return Some(id);
        }
        let qualified = QualifiedName {
            namespace,
            name: plain.clone(),
        };
        match self.host.map(|h| h.property(&qualified)) {
            Some(Ok(resolved)) => {
                let full = QualifiedName::qualified(resolved.component.manifest.namespace(), plain);
                self.properties.find(&full)
            }
            // A namespace no component in use has falls through when an
            // undeclared component has it (D-1557-1).
            Some(Err(error))
                if !matches!(error.reason, Reason::Unknown | Reason::UnknownNamespace)
                    || error.reason == Reason::UnknownNamespace
                        && self
                            .host
                            .and_then(|h| h.undeclared(Kind::Property, &qualified))
                            .is_none() =>
            {
                self.report(Diagnostic::error(span(), error.to_string()));
                None
            }
            _ => match self
                .host
                .and_then(|h| h.undeclared(Kind::Property, &qualified))
            {
                // A property of a first-party component the project does
                // not declare (D-1557-1).
                Some(undeclared) => {
                    let undeclared = undeclared.at(self.insertion());
                    self.report(undeclared.diagnostic(span(), Some(Kind::Property), &written));
                    None
                }
                None => unknown(confusable(name)),
            },
        }
    }

    /// Compiles a selector, and the steps of a `:step(..)` pseudo-class on
    /// its subject and the component states on each of its compounds.
    fn selector(
        &self,
        values: &Values<'_>,
        selector: ast::Selector<'_>,
    ) -> Option<(Selector, Option<Steps>, AskedStates)> {
        let steps_ast: Vec<_> = selector.steps().collect();
        let mut steps = EcoVec::new();
        let mut step_spec = None;
        let mut states = EcoVec::new();
        let last = steps_ast.len().checked_sub(1)?;
        self.in_page.set(
            steps_ast
                .first()
                .and_then(|(_, c)| c.element())
                .is_some_and(|ident| ident.get() == "page"),
        );
        for (i, (combinator, compound)) in steps_ast.into_iter().enumerate() {
            let (compound, spec, named) = self.compound(
                values,
                compound,
                Place {
                    subject: i == last,
                    ..Place::default()
                },
            )?;
            if spec.is_some() {
                step_spec = spec;
            }
            states.extend(named.into_iter().map(|(has, names)| {
                let asked = Asked { step: i, has };
                (asked, names)
            }));
            steps.push((combinator, compound));
        }
        // A page stands alone: no element is its parent or child, so a
        // selector that relates it to another cannot match (SPEC §5.1),
        // but for its header and footer (`page footer`, `page:first >
        // header`) and its backdrop and what that draws (`page backdrop
        // shape.edge`; §7.1).
        if steps.len() > 1
            && steps.iter().any(|(_, c)| c.name == Some(NodeName::Page))
            && !is_furniture(&steps)
            && !is_furniture_graphic(&steps)
            && !super::page_backdrop::is_page_backdrop(&steps)
        {
            let message = "a page is not inside the document or around its elements, \
                           so this selector cannot match and the rule is ignored";
            if self.applies.get() {
                self.report(Diagnostic::warning(selector.span(), message).with_hint(
                    "write page rules as `page { .. }`, and its header and footer as \
                         `page header { .. }` and `page footer { .. }`",
                ));
            }
            return None;
        }
        Some((Selector { steps }, step_spec, states))
    }

    /// Compiles a compound selector, with the steps of its `:step(..)`
    /// pseudo-class, which only the subject of a selector may have, and
    /// the states it names (SPEC §3.2): those of its element
    /// (`slider:dragging`) under `None`, and those of the child of a
    /// `:has(..)` under that pseudo-class's index.
    fn compound(
        &self,
        values: &Values<'_>,
        compound: ast::CompoundSelector<'_>,
        place: Place,
    ) -> Option<(Compound, Option<Steps>, NamedStates)> {
        let mut parts: Vec<SimpleSelector<'_>> = compound.parts().collect();
        let mut out = Compound::default();
        let mut steps = None;
        let mut own: EcoVec<Name> = EcoVec::new();
        let mut states = NamedStates::new();
        // The element a compound tests: in a `:not(..)` that names none,
        // the one the `:not(..)` stands on.
        let about = |out: &Compound| out.name.clone().or_else(|| place.outer.clone());

        if let Some(ident) = compound.element() {
            let qualified = match parts.first() {
                Some(SimpleSelector::Class(class)) if self.is_namespace(ident.get()) => {
                    let class = class.name();
                    // SPEC §5.1: `a.b` is a qualified name when `a` is the
                    // namespace of a component in use.
                    self.lint_namespace(ident.get(), ident.span());
                    Some(QualifiedName {
                        namespace: Name::new(ident.get()),
                        name: Name::new(class.get())?,
                    })
                }
                // `exam.question` where the project does not declare the
                // exam component (D-1557-1), unless `exam` names an
                // element in use, whose class `question` is.
                Some(SimpleSelector::Class(class)) if !self.is_element(ident.get()) => {
                    let written = eco_format!("{}.{}", ident.get(), class.name().get());
                    let undeclared =
                        self.host
                            .zip(Name::new(class.name().get()))
                            .and_then(|(h, name)| {
                                h.undeclared(
                                    Kind::Element,
                                    &QualifiedName {
                                        namespace: Name::new(ident.get()),
                                        name,
                                    },
                                )
                            });
                    if let Some(undeclared) = undeclared {
                        self.warn_undeclared(ident.span(), &undeclared, &written);
                        return None;
                    }
                    None
                }
                _ => None,
            };
            if qualified.is_some() {
                parts.remove(0);
            }
            let name = self.name(ident, qualified)?;
            // A name nothing has was reported as one whose rule matches
            // nothing; left out by `:not(..)`, it would match everything.
            if place.negated
                && let NodeName::Part(part) = &name
                && !self.is_part(part)
            {
                return None;
            }
            out.name = Some(name);
        }

        for part in parts {
            match part {
                SimpleSelector::Class(class) => out.classes.push(class.name().get().clone()),
                SimpleSelector::Id(id) => out.label = Some(id.label().into()),
                SimpleSelector::Attr(attr) => {
                    let test = self.attr(values, attr)?;
                    let known = self.lint_attr_field(
                        about(&out).as_ref(),
                        &test.field,
                        attr.field().span(),
                        place.negated,
                    );
                    // As for an unknown element's name.
                    if place.negated && !known {
                        return None;
                    }
                    out.attrs.push(test);
                }
                SimpleSelector::Pseudo(pseudo) => {
                    let name = pseudo.name();
                    let span = pseudo.span();
                    let position = |what: &str| -> Option<u32> {
                        match pseudo.position().and_then(|n| u32::try_from(n).ok()) {
                            Some(n) if n >= 1 => Some(n),
                            _ => {
                                self.error(span, eco_format!("`:{what}(n)` counts from 1"));
                                None
                            }
                        }
                    };
                    // A page is told apart by being the first and by its
                    // side (SPEC §7.1); its place in the build is known
                    // only once its pages are, so `:last` and `:nth(n)`
                    // cannot match it. It has no place in a table either.
                    if about(&out) == Some(NodeName::Page)
                        && matches!(
                            name.get().as_str(),
                            "last" | "nth" | "nth-col" | "nth-row" | "header"
                        )
                    {
                        // A malformed position is still an error.
                        let written = match name.get().as_str() {
                            of @ ("nth" | "nth-col" | "nth-row") => {
                                eco_format!("{of}({})", position(of)?)
                            }
                            other => other.into(),
                        };
                        self.warn_not_yet(
                            span,
                            eco_format!(
                                "`page:{written}` cannot match: pages are told apart only as \
                                 the first and by their side, `page:first`, `page:left` and \
                                 `page:right`, so the rule is ignored"
                            ),
                        );
                        return None;
                    }
                    if matches!(name.get().as_str(), "left" | "right")
                        && about(&out) != Some(NodeName::Page)
                    {
                        self.report(
                            Diagnostic::warning(
                                span,
                                eco_format!(
                                    "`:{}` tells pages apart by their side, so it matches \
                                     only `page`; the rule is ignored",
                                    name.get()
                                ),
                            )
                            .with_hint("write `page:left { .. }` or `page:right { .. }`"),
                        );
                        return None;
                    }
                    // A page has no children, and steps belong to slides.
                    if about(&out) == Some(NodeName::Page)
                        && matches!(name.get().as_str(), "has" | "step")
                    {
                        self.warn_not_yet(
                            span,
                            eco_format!(
                                "`page:{}(..)` cannot match yet: a page has no children or steps, \
                                 so the rule is ignored",
                                name.get()
                            ),
                        );
                        return None;
                    }
                    match name.get().as_str() {
                        "first" => out.pseudos.push(Pseudo::First),
                        "left" => out.pseudos.push(Pseudo::Left),
                        "right" => out.pseudos.push(Pseudo::Right),
                        "last" => out.pseudos.push(Pseudo::Last),
                        "nth" => out.pseudos.push(Pseudo::Nth(position("nth")?)),
                        "nth-col" => out.pseudos.push(Pseudo::NthCol(position("nth-col")?)),
                        "nth-row" => out.pseudos.push(Pseudo::NthRow(position("nth-row")?)),
                        "header" => out.pseudos.push(Pseudo::Header),
                        "has" => {
                            let Some(inner) = pseudo.has() else {
                                self.error(
                                    span,
                                    "`:has(..)` names a child, such as `:has(answer)`",
                                );
                                return None;
                            };
                            let within = Place {
                                negated: place.negated,
                                ..Place::default()
                            };
                            let (inner, _, named) = self.compound(values, inner, within)?;
                            // A child is seen without its position or
                            // children, so only a `:not` of what it is
                            // itself may test it (D-1342-1).
                            let plain =
                                |p: &Pseudo| matches!(p, Pseudo::Not(n) if n.pseudos.is_empty());
                            if !inner.pseudos.iter().all(plain) {
                                self.error(
                                    span,
                                    "the child in `:has(..)` cannot have pseudo-classes, \
                                     but for `:not(..)` without any",
                                );
                                return None;
                            }
                            let has = Some(out.pseudos.len());
                            states.extend(named.into_iter().map(|(_, names)| (has, names)));
                            out.pseudos.push(Pseudo::Has(Box::new(inner)));
                        }
                        "not" => {
                            let Some(inner) = pseudo.negated() else {
                                self.error(
                                    span,
                                    "`:not(..)` names what to leave out, such as `:not(.hard)`",
                                );
                                return None;
                            };
                            let within = Place {
                                negated: true,
                                outer: about(&out),
                                ..Place::default()
                            };
                            let (inner, ..) = self.compound(values, inner, within)?;
                            // A page is told apart only as the first and by
                            // its side, and has one master's name.
                            if out.name == Some(NodeName::Page)
                                && (inner.label.is_some()
                                    || !inner.attrs.is_empty()
                                    || inner.classes.len() > 1
                                    || inner.pseudos.iter().any(|p| {
                                        !matches!(p, Pseudo::First | Pseudo::Left | Pseudo::Right)
                                    }))
                            {
                                self.warn_not_yet(
                                    span,
                                    "`page:not(..)` tests a page as the first, by its side or \
                                     by its master's name, so this rule is ignored",
                                );
                                return None;
                            }
                            out.pseudos.push(Pseudo::Not(Box::new(inner)));
                        }
                        "step" => {
                            if !place.subject {
                                self.error(
                                    span,
                                    "`:step(..)` belongs on the last compound of a selector, outside \
                                     `:has(..)` and `:not(..)`",
                                );
                                return None;
                            }
                            let Some(spec) = pseudo.steps() else {
                                self.error(span, "`:step(..)` names steps, such as `:step(2-)`");
                                return None;
                            };
                            steps = Some(spec.ranges().map(|r| r.bounds()).collect());
                        }
                        other => {
                            let about = about(&out);
                            let declared = self.element_states(about.as_ref());
                            if let Some(state) = declared.iter().find(|s| s.as_str() == other) {
                                // A rule on states applies while elements
                                // are in them, and only repaints what the
                                // rules without states set (D-1342-2).
                                if place.negated {
                                    self.report(
                                        Diagnostic::error(
                                            span,
                                            eco_format!(
                                                "`:{other}`, a component state, cannot stand in \
                                                 `:not(..)`"
                                            ),
                                        )
                                        .with_hint(
                                            eco_format!(
                                                "set how the element looks out of the state in a \
                                             rule without it, and what changes in a rule on \
                                             `:{other}`"
                                            ),
                                        ),
                                    );
                                    return None;
                                }
                                if !own.contains(state) {
                                    own.push(state.clone());
                                }
                                continue;
                            }
                            if let (false, Some(NodeName::Element(element))) =
                                (declared.is_empty(), &about)
                            {
                                let list = declared
                                    .iter()
                                    .map(|s| eco_format!("`:{s}`"))
                                    .collect::<Vec<_>>()
                                    .join(", ");
                                self.report(
                                    Diagnostic::warning(
                                        span,
                                        eco_format!(
                                            "`{}` has no state `{other}`; the rule is ignored",
                                            element.name
                                        ),
                                    )
                                    .with_hint(eco_format!("its states are {list}")),
                                );
                                return None;
                            }
                            self.report(Diagnostic::warning(span, eco_format!("unknown pseudo-class `:{other}`; the rule is ignored"))
                                    .with_hint("the pseudo-classes are `:first`, `:last`, `:nth(n)`, `:nth-col(n)`, `:nth-row(n)`, `:header`, `:has(..)`, `:not(..)` and `:step(..)`, `:left` and `:right` for pages, and the states a component declares for its elements, such as `slider:dragging`"),
                            );
                            return None;
                        }
                    }
                }
            }
        }
        // A page has one master's name at most (`page.landscape`, chosen
        // by `break-before: page(landscape)`; SPEC §7.1).
        if out.name == Some(NodeName::Page) && out.classes.len() > 1 {
            self.warn_not_yet(
                compound.span(),
                eco_format!(
                    "a page has one master's name, so `page.{}` cannot match and the \
                     rule is ignored",
                    out.classes.join(".")
                ),
            );
            return None;
        }
        // The page's view has no label or fields either.
        if out.name == Some(NodeName::Page) && (out.label.is_some() || !out.attrs.is_empty()) {
            self.warn_not_yet(
                compound.span(),
                "this page selector cannot match yet: a page has no label or fields, \
                 so the rule is ignored",
            );
            return None;
        }
        if !own.is_empty() {
            states.push((None, own));
        }
        Some((out, steps, states))
    }

    /// The states a component declares for an element (SPEC §3.2): none
    /// for a built-in element, a part or a page.
    fn element_states(&self, name: Option<&NodeName>) -> &[Name] {
        let (Some(host), Some(NodeName::Element(element))) = (self.host, name) else {
            return &[];
        };
        let Some(namespace) = &element.namespace else {
            return &[];
        };
        host.components()
            .find(|c| c.manifest.namespace() == *namespace)
            .map_or(&[], |c| c.states(element.name.as_str()))
    }

    /// Whether a name is a part in use: a part of every element, or the
    /// item or piece of a header or footer in a selector that starts at
    /// `page` (D-1331-1).
    fn is_part(&self, name: &Name) -> bool {
        self.parts.contains(name)
            || (self.in_page.get() && FURNITURE_PARTS.contains(&name.as_str()))
    }

    /// Whether a name, unqualified, names an element or part in use: the
    /// page, a built-in element, an element of a component in use or the
    /// project's own, or a part.
    fn is_element(&self, name: &str) -> bool {
        name == "page"
            || builtin(name).is_some()
            || Name::new(name).is_some_and(|name| {
                self.parts.contains(&name)
                    || self
                        .host
                        .is_some_and(|h| h.element(&QualifiedName::unqualified(name)).is_ok())
            })
    }

    /// Whether a name is the namespace of a component in use.
    fn is_namespace(&self, name: &str) -> bool {
        self.host.is_some_and(|h| {
            h.components()
                .any(|c| c.manifest.namespace().as_str() == name)
        })
    }

    /// Warns when a namespace written in a selector is also an element's
    /// name (SPEC §5.1).
    fn lint_namespace(&self, name: &str, span: Span) {
        let is_element = builtin(name).is_some()
            || Name::new(name).is_some_and(|n| {
                self.host
                    .is_some_and(|h| h.element(&QualifiedName::unqualified(n)).is_ok())
            });
        if is_element {
            self.report(Diagnostic::warning(
                    span,
                    eco_format!("`{name}` is a component namespace and an element, so `{name}.` reads as the namespace"),
                )
                .with_code("namespace-element")
                .with_hint(eco_format!("to style `{name}` elements with a class, rename the class or the element")),
            );
        }
    }

    /// Resolves the name of a compound.
    fn name(&self, ident: ast::Ident<'_>, qualified: Option<QualifiedName>) -> Option<NodeName> {
        let span = ident.span();
        if let Some(qualified) = qualified {
            return match self.host.map(|h| h.element(&qualified)) {
                Some(Ok(_)) => Some(NodeName::Element(qualified)),
                Some(Err(error)) => {
                    self.warn(span, eco_format!("{error}; the rule is ignored"));
                    None
                }
                None => None,
            };
        }
        let text = ident.get();
        if text == "page" {
            return Some(NodeName::Page);
        }
        let name = Name::new(text)?;
        let own = self.own.borrow().clone();
        if let Some(own) = &own {
            let full = QualifiedName::qualified(own.clone(), name.clone());
            if self.host.is_some_and(|h| h.element(&full).is_ok()) {
                return Some(NodeName::Element(full));
            }
        }
        if builtin(text).is_some() {
            return Some(NodeName::Element(QualifiedName::unqualified(name)));
        }
        if own.is_some() {
            // A component's sheet never resolves through the lockfile.
            if !self.is_part(&name) {
                self.warn(
                    span,
                    eco_format!("unknown element `{name}`; the rule matches nothing"),
                );
            }
            return Some(NodeName::Part(name));
        }
        match self
            .host
            .map(|h| h.element(&QualifiedName::unqualified(name.clone())))
        {
            Some(Ok(resolved)) => {
                return Some(NodeName::Element(QualifiedName::qualified(
                    resolved.component.manifest.namespace(),
                    name,
                )));
            }
            Some(Err(error)) if error.reason != Reason::Unknown => {
                self.warn(span, eco_format!("{error}; the rule is ignored"));
                return None;
            }
            _ => {}
        }
        if !self.is_part(&name) {
            let message = eco_format!("unknown element `{name}`; the rule matches nothing");
            // An element of a first-party component the project does not
            // declare (D-1557-1).
            match self.host.and_then(|h| {
                h.undeclared(Kind::Element, &QualifiedName::unqualified(name.clone()))
            }) {
                Some(undeclared) => self.warn_undeclared(span, &undeclared, name.as_str()),
                None => self.warn(span, message),
            }
        }
        Some(NodeName::Part(name))
    }

    /// Compiles a `render` block (SPEC §5.3): resolves the element it
    /// renders as a selector's element name, and compiles its parts against
    /// the element's schema. `None` after an error, which is reported.
    fn compile_template(
        &self,
        values: &Values<'_>,
        render: ast::RenderBlock<'_>,
        priority: (Origin, u32),
        applies: bool,
    ) -> Option<Template> {
        if render.to_untyped().diagnosis().errors {
            return None;
        }
        let idents: Vec<ast::Ident<'_>> = render.element().collect();
        let (ident, qualified) = match idents[..] {
            [ident] => (ident, None),
            [namespace, ident] => {
                let qualified = QualifiedName {
                    namespace: Some(Name::new(namespace.get())?),
                    name: Name::new(ident.get())?,
                };
                (ident, Some(qualified))
            }
            _ => return None,
        };
        let element = match self.name(ident, qualified)? {
            NodeName::Element(element) => element,
            NodeName::Part(name) => {
                // An unknown name was reported as one that matches nothing.
                if self.parts.contains(&name) {
                    self.error(
                        ident.span(),
                        eco_format!("`{name}` is a part, not an element, so it has no template"),
                    );
                }
                return None;
            }
            NodeName::Page => {
                self.error(ident.span(), "pages have no render templates");
                return None;
            }
        };
        let schema = crate::model::schema(self.db, self.values.project, &element);
        Compile {
            db: self.db,
            values,
            schema,
            applies,
        }
        .template(render, element, priority)
    }

    /// What is wrong with a `show-only` value, with a hint: each name must
    /// be an element or a part of one (a slot or content field) of the
    /// elements in use (SPEC §6.2, #591). A name that is neither would
    /// keep nothing of the element, which then shows nothing at all. Any
    /// element's part is allowed, since `show-only` keeps what elements at
    /// any depth hold.
    pub(super) fn check_show_only(
        &self,
        value: &Declared,
    ) -> Option<(EcoString, Option<EcoString>)> {
        // Without the components, which are reported, their names are not
        // known: nothing is judged.
        self.host?;
        let items: Vec<Declared> = match value {
            Declared::List(items) => items.iter().cloned().collect(),
            // Content writes a list as an array.
            Declared::Value(eval::Value::Array(items)) => {
                items.iter().cloned().map(Declared::Value).collect()
            }
            single => vec![single.clone()],
        };
        let elements: Vec<EcoString> = builtins()
            .iter()
            .map(|b| EcoString::from(b.schema.name.as_str()))
            .chain(
                self.host
                    .into_iter()
                    .flat_map(|h| h.components())
                    .flat_map(|c| {
                        let namespace = c.manifest.namespace();
                        c.declarations.elements.iter().flat_map(move |e| {
                            [
                                EcoString::from(e.name.as_str()),
                                eco_format!("{namespace}.{}", e.name),
                            ]
                        })
                    }),
            )
            .collect();
        for item in &items {
            let name: EcoString = match item {
                Declared::Keyword(word) => word.as_str().into(),
                Declared::Value(eval::Value::Str(text)) => text.clone(),
                _ => continue,
            };
            let known = elements.contains(&name)
                || Name::new(&name).is_some_and(|n| self.parts.contains(&n));
            if known {
                continue;
            }
            let names = elements
                .iter()
                .cloned()
                .chain(self.parts.iter().map(|p| EcoString::from(p.as_str())))
                .collect::<Vec<_>>();
            let hint = super::value::closest(&name, names.iter())
                .map(|close| eco_format!("did you mean `{close}`?"));
            return Some((
                eco_format!(
                    "`{name}` is neither an element nor a part of one, so the element \
                     would show nothing"
                ),
                hint,
            ));
        }
        None
    }

    /// Warns that an attribute test reads a field that the element of its
    /// compound does not have, so it matches nothing (SPEC §5.1, #591):
    /// neither a field of its schema, its body or a slot, nor a field every
    /// element takes. A compound without an element's name is not judged.
    /// Whether the field is one it may have; in a `:not(..)` (`negated`),
    /// the rule is left out otherwise.
    fn lint_attr_field(
        &self,
        name: Option<&NodeName>,
        field: &EcoString,
        span: Span,
        negated: bool,
    ) -> bool {
        let Some(NodeName::Element(element)) = name else {
            return true;
        };
        let Some(schema) = crate::model::schema(self.db, self.values.project, element) else {
            return true;
        };
        let mut known: Vec<EcoString> = schema
            .fields
            .iter()
            .map(|f| f.name.as_str().into())
            .collect();
        if let Body::Slots(slots) = &schema.body {
            known.extend(slots.iter().map(|s| s.name.as_str().into()));
        }
        if schema.body != Body::None {
            known.push(folio_component::BODY.into());
        }
        known.extend(
            folio_component::UNIVERSAL_FIELDS
                .iter()
                .chain(folio_component::LAYOUT_HINTS)
                .map(|&f| EcoString::from(f)),
        );
        // Fields evaluation gives built-in elements beyond their schemas.
        if element.namespace.is_none() {
            known.extend(
                EVALUATED_FIELDS
                    .iter()
                    .filter(|(e, _)| *e == element.name.as_str())
                    .map(|&(_, f)| EcoString::from(f)),
            );
        }
        // A slide and the document take any field they say of themselves
        // (D-1638-1, D-2053-1).
        if known.contains(field)
            || (element.namespace.is_none() && matches!(element.name.as_str(), "slide" | "doc"))
        {
            return true;
        }
        let mut diagnostic = Diagnostic::warning(
            span,
            if negated {
                eco_format!(
                    "`{element}` has no field `{field}`, so `:not(..)` would leave nothing out; \
                     the rule is ignored"
                )
            } else {
                eco_format!("`{element}` has no field `{field}`, so this test matches nothing")
            },
        );
        if field.as_str() == "label" {
            diagnostic = diagnostic.with_hint("select an element by its label with `#name`");
        } else if let Some(close) = super::value::closest(field, known.iter()) {
            diagnostic = diagnostic.with_hint(eco_format!("did you mean `{close}`?"));
        }
        self.report(diagnostic);
        false
    }

    fn attr(&self, values: &Values<'_>, attr: ast::AttrSelector<'_>) -> Option<AttrTest> {
        let field = attr.field().get().clone();
        let test = match (attr.op(), attr.value()) {
            (Some(op), Some(expr)) => {
                let value = match values.single(expr)? {
                    Declared::Value(v) => v,
                    // `[difficulty=extension]` compares with a string.
                    Declared::Keyword(word) => eval::Value::Str(word.as_str().into()),
                    _ => {
                        self.error(expr.span(), "an attribute test compares with one value");
                        return None;
                    }
                };
                Some((op, value))
            }
            _ => None,
        };
        Some(AttrTest { field, test })
    }

    /// Warns that a selector names, as `written`, an element of a
    /// first-party component the project does not declare (D-1557-1),
    /// with the hint and fix that declare it.
    fn warn_undeclared(&self, span: Span, undeclared: &Undeclared<'_>, written: &str) {
        let undeclared = undeclared.at(self.insertion());
        let mut warning = Diagnostic::warning(
            span,
            eco_format!(
                "{}; the rule matches nothing",
                undeclared.message(Some(Kind::Element), written)
            ),
        )
        .with_code(Undeclared::CODE)
        .with_hint(undeclared.hint());
        if let Some(fix) = undeclared.fix() {
            warning = warning.with_fix(fix);
        }
        self.report(warning);
    }

    /// Where `folio.toml` takes a component's declaration, for the fix of
    /// a `component-undeclared` diagnostic (D-1557-1).
    fn insertion(&self) -> Option<&'a crate::project::Insertion> {
        crate::db::component_insertion(self.db, self.values.project).as_ref()
    }

    /// Reports a diagnostic, naming the component and the place in its
    /// default stylesheet or template when it is about one (#386, #777).
    fn report(&self, diagnostic: Diagnostic) {
        if self.quiet.get() {
            return;
        }
        let diagnostic = match &*self.sheet.borrow() {
            Some(text) => text.locate(diagnostic),
            None => diagnostic,
        };
        diag::report(self.db, diagnostic);
    }

    fn error(&self, span: Span, message: impl Into<EcoString>) {
        self.report(Diagnostic::error(span, message));
    }

    /// Warns that something cannot work yet, when the rule applies.
    fn warn_not_yet(&self, span: Span, message: impl Into<EcoString>) {
        if self.applies.get() {
            self.warn(span, message);
        }
    }

    fn warn(&self, span: Span, message: impl Into<EcoString>) {
        self.report(Diagnostic::warning(span, message));
    }
}

/// Reports each token set in a block that is not a style rule's: a render
/// template's, an `@export` block's, a slide layout's or a slide master's
/// placeholder rule. Only a style rule sets a token, for the subtree of
/// what it matches (SPEC §5.1, D-1636-1).
fn report_misplaced_tokens(db: &dyn Db, node: &SyntaxNode, parent: Option<SyntaxKind>) {
    for child in node.children() {
        if child.kind() == SyntaxKind::TokenDecl
            && node.kind() == SyntaxKind::RuleBlock
            && parent != Some(SyntaxKind::StyleRule)
            && !child.diagnosis().errors
            && let Some(decl) = child.cast::<ast::TokenDecl<'_>>()
        {
            diag::report(
                db,
                Diagnostic::error(decl.name().span(), "only a style rule can set a token")
                    .with_hint(
                        "define the token at the top level, or set it in a rule on the \
                         elements whose subtree takes it",
                    ),
            );
        }
        report_misplaced_tokens(db, child, Some(node.kind()));
    }
}

/// The fields evaluation gives built-in elements beyond their schemas:
/// a formula's math tree, a cell's column and whether a grid holds rows
/// (`eval::math`, `eval::grid`), whether an image's file is missing
/// (`eval::element`), and whether it stands for a camera's (`eval::runtime`).
const EVALUATED_FIELDS: [(&str, &str); 5] = [
    ("math", "tree"),
    ("cell", "column"),
    ("grid", eval::HAS_ROWS),
    ("image", eval::MISSING),
    ("image", eval::CAMERA),
];

/// A declared value as plain data, for comparing with a property's initial
/// value.
enum Plain {
    /// The same value at every font size.
    Value(folio_component::Value),
    /// A value in `em` that differs by font size, or a render template.
    Set,
    /// A value that cannot be computed.
    Unknown,
}

/// A declared value as plain data. It is computed at two font sizes: a
/// value in ems that equals the initial value at one size is not initial
/// at the other. `content` says whether it comes from content, which
/// writes keywords as strings (see [`coerce`]).
fn plain_value(property: &Property, value: Option<&Declared>, content: bool) -> Plain {
    let Some(value) = value else {
        return Plain::Set;
    };
    let at = |size: f64| {
        compute(value, folio_component::Abs::pt(size))
            .ok()
            .map(|v| coerce(v, &property.ty, content))
    };
    match (at(10.0), at(13.0)) {
        (Some(a), Some(b)) if a == b => Plain::Value(a),
        (None, None) => Plain::Unknown,
        _ => Plain::Set,
    }
}

/// The view of a page that rules are matched against (SPEC §7.1): no
/// classes, label, fields, position, parent or children.
pub(super) fn page_view() -> NodeView {
    NodeView {
        subject: Subject {
            name: NodeName::Page,
            classes: EcoVec::new(),
            label: None,
            fields: EcoVec::new(),
        },
        pos: Position::default(),
        prev: EcoVec::new(),
        children: EcoVec::new(),
    }
}

/// Whether a selector names a page's header or footer, or an item or a
/// piece of one: `page header`, `page.landscape > footer`, `page header
/// start`, `page footer piece.stamp`, `page header end piece.stamp`
/// (D-1331-1). The page's furniture is matched as parts of the page, and
/// only so.
pub(super) fn is_furniture(steps: &[(Option<ast::Combinator>, Compound)]) -> bool {
    let related = |c: &Option<ast::Combinator>| {
        matches!(
            c,
            Some(ast::Combinator::Descendant | ast::Combinator::Child)
        )
    };
    let named = |compound: &Compound, names: &[&str]| matches!(&compound.name, Some(NodeName::Part(name)) if names.contains(&name.as_str()));
    let Some(((_, page), rest)) = steps.split_first() else {
        return false;
    };
    if page.name != Some(NodeName::Page) || !rest.iter().all(|(c, _)| related(c)) {
        return false;
    }
    match rest {
        [(_, part)] => named(part, &FURNITURE),
        [(_, part), (_, item)] => named(part, &FURNITURE) && named(item, &FURNITURE_PARTS),
        [(_, part), (_, item), (_, piece)] => {
            named(part, &FURNITURE)
                && named(item, &FURNITURE_ITEMS)
                && named(piece, &[FURNITURE_PIECE])
        }
        _ => false,
    }
}

/// Whether a selector names a graphic primitive drawn in a page's header or
/// footer, or in an item or a piece of one, or a primitive's label
/// (D-2058-1): `page header shape.icon`, `page footer end path`,
/// `page header piece.chip shape`, `page header shape label`.
pub(super) fn is_furniture_graphic(steps: &[(Option<ast::Combinator>, Compound)]) -> bool {
    // The furniture the primitives stand in, then the primitives.
    let Some(split) = steps.iter().position(|(_, compound)| {
        matches!(&compound.name, Some(NodeName::Element(name))
            if name.namespace.is_none() && super::template::is_graphic(name.name.as_str()))
    }) else {
        return false;
    };
    let (place, graphics) = steps.split_at(split);
    is_furniture(place)
        && graphics.iter().all(|(combinator, compound)| {
            matches!(
                combinator,
                Some(ast::Combinator::Descendant | ast::Combinator::Child)
            ) && match &compound.name {
                None => true,
                Some(NodeName::Element(name)) => {
                    name.namespace.is_none() && super::template::is_graphic(name.name.as_str())
                }
                Some(_) => false,
            }
        })
}

/// The parts of a page (SPEC §7.1).
pub(crate) const FURNITURE: [&str; 2] = ["header", "footer"];

/// The items of a header or footer, set at the start, the centre and the
/// end of its line (SPEC §7.8, D-1331-1).
pub(crate) const FURNITURE_ITEMS: [&str; 3] = ["start", "center", "end"];

/// The part of a header or footer that `piece(..)` prints (D-1331-1).
pub(crate) const FURNITURE_PIECE: &str = "piece";

/// The parts inside a header or footer: its items and its pieces.
const FURNITURE_PARTS: [&str; 4] = ["start", "center", "end", FURNITURE_PIECE];

/// The box properties a piece of furniture takes (D-1331-1).
const PIECE_BOX: [&str; 14] = [
    "padding",
    "padding-top",
    "padding-right",
    "padding-bottom",
    "padding-left",
    "padding-start",
    "padding-end",
    "border",
    "border-top",
    "border-right",
    "border-bottom",
    "border-left",
    "background",
    "border-radius",
];

/// The fields of slides that the stylesheets' headers and footers print
/// with `field(slide.<name>)`, or that attribute tests on slides read
/// (D-1638-1); `None` where one calls a
/// component's furniture function, which is given every field of the slide,
/// so that any may be read.
pub(crate) fn slide_fields_read(cascade: &Cascade) -> Option<HashSet<EcoString>> {
    fn visit(value: &Declared, out: &mut HashSet<EcoString>) -> bool {
        match value {
            Declared::Call(name, args) => {
                if name.as_str() == "field"
                    && let [Declared::Keyword(field), Declared::Keyword(of)] = args.as_slice()
                    && of.as_str() == "slide"
                {
                    out.insert(field.as_str().into());
                    return true;
                }
                if !folio_component::is_reserved_furniture(name.as_str())
                    && name.as_str() != FURNITURE_PIECE
                {
                    return false;
                }
                args.iter().all(|arg| visit(arg, out))
            }
            Declared::List(items) => items.iter().all(|item| visit(item, out)),
            Declared::Value(_) | Declared::Keyword(_) => true,
        }
    }
    let content = super::builtin(&cascade.properties, "content");
    let mut out = HashSet::new();
    // What attribute tests on slides read: `slide[mode="solo"]`.
    for rule in &cascade.rules {
        for (_, compound) in &rule.selector.steps {
            if matches!(&compound.name, Some(NodeName::Element(e))
                if e.namespace.is_none() && e.name.as_str() == "slide")
            {
                out.extend(compound.attrs.iter().map(|a| a.field.clone()));
                // And `slide:not([mode="solo"])`.
                for inner in compound.negated() {
                    out.extend(inner.attrs.iter().map(|a| a.field.clone()));
                }
            }
        }
    }
    for rule in &cascade.rules {
        if !is_furniture(&rule.selector.steps) {
            continue;
        }
        for decl in &rule.declarations {
            if decl.prop == content
                && let Some(value) = decl.value.declared()
                && !visit(value, &mut out)
            {
                return None;
            }
        }
    }
    Some(out)
}

/// The names of fields that the stylesheets of a project and of its
/// components read anywhere (D-2053-1): those after `doc.`, in `field(..)`
/// and in attribute tests. The document's own fields are checked against
/// it, so a field that only another build's stylesheet prints is not
/// warned of in this one.
#[salsa::tracked(returns(ref))]
pub(crate) fn sheet_fields(db: &dyn Db, project: Project) -> BTreeSet<EcoString> {
    fn visit(node: &SyntaxNode, out: &mut BTreeSet<EcoString>) {
        if let Some(access) = node.cast::<ast::FieldAccess<'_>>()
            && matches!(access.target(), ast::Expr::Ident(of) if of.get() == "doc")
        {
            out.insert(access.field().get().clone());
        } else if let Some(call) = node.cast::<ast::FuncCall<'_>>()
            && matches!(call.callee(), ast::Expr::Ident(name) if name.get() == "field")
        {
            for arg in call.args().items() {
                if let ast::Arg::Pos(ast::Expr::Ident(name)) = arg {
                    out.insert(name.get().clone());
                }
            }
        } else if let Some(test) = node.cast::<ast::AttrSelector<'_>>() {
            out.insert(test.field().get().clone());
        }
        for child in node.children() {
            visit(child, out);
        }
    }
    let mut out = BTreeSet::new();
    for (path, file) in project.sources(db) {
        if path.extension() == Some("fsty") {
            visit(file.source(db).root(), &mut out);
        }
    }
    for (_, sheet) in component_host(db, project)
        .iter()
        .flat_map(|host| host.stylesheets())
    {
        if let Some(source) = &sheet.source {
            visit(source.root(), &mut out);
        }
    }
    out
}

/// Warns of each field the document says of itself that no stylesheet of
/// the project reads (D-2053-1).
pub(super) fn unread_doc_fields(db: &dyn Db, project: Project, doc: &eval::Element) {
    for (name, _) in doc.fields.iter() {
        if crate::model::is_doc_own_field(&doc.name, name)
            && !sheet_fields(db, project).contains::<str>(name)
        {
            diag::report(
                db,
                Diagnostic::warning(
                    doc.span,
                    eco_format!("the document's field `{name}` is not printed"),
                )
                .with_hint(eco_format!(
                    "a header or footer prints it with `field(doc.{name})` in its `content`"
                )),
            );
        }
    }
}

/// Whether a furniture selector's subject is a piece, which takes a box:
/// padding, borders and a background (D-1331-1).
pub(super) fn is_furniture_piece(steps: &[(Option<ast::Combinator>, Compound)]) -> bool {
    is_furniture(steps)
        && steps.last().is_some_and(
            |(_, c)| matches!(&c.name, Some(NodeName::Part(name)) if name.as_str() == FURNITURE_PIECE),
        )
}

/// A subject compound written out for a warning: its element's name, its
/// first class or its label, in code.
fn describe(subject: &Compound) -> EcoString {
    match (&subject.name, subject.classes.first(), &subject.label) {
        (Some(NodeName::Element(name)), ..) => eco_format!("`{name}`"),
        (Some(NodeName::Part(name)), ..) => eco_format!("`{name}`"),
        (_, Some(class), _) => eco_format!("`.{class}`"),
        (_, None, Some(label)) => eco_format!("`#{{{label}}}`"),
        _ => "this selector's subject".into(),
    }
}

/// Why a declaration cannot apply where it stands (SPEC §5.2, §7.9).
enum Inapplicable {
    /// A page property on something other than a page: what the selectors
    /// name, written out.
    OffPage(Vec<EcoString>),
    /// Another property on a page.
    OnPage,
    /// `content` on something other than a page or its header or footer.
    OffFurniture(Vec<EcoString>),
    /// A block property on a page's header or footer.
    Furniture,
    /// A property of a box on a marker.
    Marker,
    /// A property of the document's pages as a whole in a rule for some
    /// pages.
    SomePages,
    /// A block property on elements that are always inline.
    Inline(Vec<QualifiedName>),
    /// `width` on inline elements other than an image or a drawing.
    Width(Vec<QualifiedName>),
    /// A property of an image's box on elements other than an image.
    NotImage(Vec<QualifiedName>),
}

impl Inapplicable {
    fn same_kind(&self, other: &Self) -> bool {
        std::mem::discriminant(self) == std::mem::discriminant(other)
    }

    /// Adds the names of another reason of the same kind.
    fn merge(&mut self, other: Self) {
        match (self, other) {
            (Self::Inline(names), Self::Inline(more))
            | (Self::Width(names), Self::Width(more))
            | (Self::NotImage(names), Self::NotImage(more)) => {
                for name in more {
                    if !names.contains(&name) {
                        names.push(name);
                    }
                }
            }
            (Self::OffPage(names), Self::OffPage(more))
            | (Self::OffFurniture(names), Self::OffFurniture(more)) => {
                for name in more {
                    if !names.contains(&name) {
                        names.push(name);
                    }
                }
            }
            _ => {}
        }
    }

    /// The warning at the declaration. `all` says whether it applies to
    /// none of its rule's selectors; otherwise the warning says what it has
    /// no effect on.
    fn diagnostic(&self, property: &Property, all: bool, span: Span) -> Diagnostic {
        let name = &property.name;
        let join = |names: &[EcoString]| {
            let mut out = EcoString::new();
            for (i, n) in names.iter().enumerate() {
                if i > 0 {
                    out.push_str(if i + 1 == names.len() { " and " } else { ", " });
                }
                out.push_str(n);
            }
            out
        };
        let list = |names: &[QualifiedName]| {
            join(
                &names
                    .iter()
                    .map(|n| eco_format!("`{n}`"))
                    .collect::<Vec<_>>(),
            )
        };
        let effect = |on: &str| {
            if all {
                EcoString::from("so this declaration has no effect")
            } else {
                eco_format!("so it has no effect on {on}")
            }
        };
        match self {
            Self::OffPage(what) => Diagnostic::warning(
                span,
                eco_format!("`{name}` applies to pages only, {}", effect(&join(what))),
            )
            .with_hint("set it in the `page { .. }` rule"),
            Self::OffFurniture(what) => Diagnostic::warning(
                span,
                eco_format!(
                    "`{name}` applies to pages and their headers and footers only, {}",
                    effect(&join(what))
                ),
            )
            .with_hint(
                "set what a header or footer prints in `page header { .. }` or \
                 `page footer { .. }`, and what a blank page prints in `page.blank { .. }`",
            ),
            Self::SomePages => Diagnostic::warning(
                span,
                eco_format!(
                    "`{name}` is set for all of a document's pages at once, {}",
                    effect("these pages")
                ),
            )
            .with_hint("set it in the `page { .. }` rule"),
            Self::Furniture => Diagnostic::warning(
                span,
                eco_format!(
                    "`{name}` does not apply to a page's header or footer, {}",
                    effect("headers and footers")
                ),
            )
            .with_hint(
                "a header or footer takes `content`, `extend` and the text properties, such as \
                 `font-size` and `align`",
            ),
            Self::Marker => Diagnostic::warning(
                span,
                eco_format!("`{name}` does not apply to a marker, {}", effect("markers")),
            )
            .with_hint(
                "a marker takes the text properties, such as `font`, `font-weight` and \
                 `color`; its place is set on its element with `marker-position`",
            ),
            Self::OnPage => Diagnostic::warning(
                span,
                eco_format!("`{name}` does not apply to pages, {}", effect("pages")),
            )
            .with_hint(
                "a `page` rule takes the page properties (`page-size`, `margin-top` …), \
                 `counter-reset` and `font-size`; style the document as `doc { .. }`",
            ),
            Self::Inline(elements) => {
                let which = if elements.len() == 1 {
                    "which is"
                } else {
                    "which are"
                };
                let names = list(elements);
                Diagnostic::warning(
                    span,
                    eco_format!(
                        "`{name}` does not apply to {names}, {which} inline, {}",
                        effect(&names)
                    ),
                )
                .with_hint(if property.group == GroupId::EXTENT {
                    "`extend` widens a block into a margin column; inline content has no \
                     extent of its own"
                } else {
                    "the block properties apply to blocks; Folio does not draw boxes \
                     around inline content yet"
                })
            }
            Self::Width(elements) => {
                let which = if elements.len() == 1 {
                    "which is"
                } else {
                    "which are"
                };
                let names = list(elements);
                Diagnostic::warning(
                    span,
                    eco_format!(
                        "`width` does not apply to {names}, {which} inline, {}",
                        effect(&names)
                    ),
                )
                .with_hint(
                    "`width` sizes blocks, images, drawings and the slides of a handout; \
                     inline content is as wide as its text",
                )
            }
            Self::NotImage(elements) => {
                let names = list(elements);
                Diagnostic::warning(
                    span,
                    eco_format!(
                        "`{}` applies only to images, not to {names}, {}",
                        property.name,
                        effect(&names)
                    ),
                )
                .with_hint("it shapes an image's box and how the image fills it")
            }
        }
    }
}

/// Why a value of `display` is not a placeholder of one text (SPEC §6.3):
/// `placeholder(..)` takes exactly one string. `None` for any other
/// property or value.
fn check_placeholder(property: &Property, value: &Declared) -> Option<&'static str> {
    if property.name.namespace.is_some() || property.name.name.as_str() != "display" {
        return None;
    }
    let Declared::Call(name, args) = value else {
        return None;
    };
    if name.as_str() != "placeholder" {
        return None;
    }
    match &args[..] {
        [Declared::Value(eval::Value::Str(_))] => None,
        [] => Some("`placeholder` needs the text to show"),
        [_] => Some("`placeholder` takes a string"),
        _ => Some("`placeholder` takes one string"),
    }
}

/// Whether a declaration's value is a single `none` or `auto`, which a
/// template property takes as a value rather than a template.
fn is_keyword_value(decl: ast::Declaration<'_>) -> bool {
    let mut values = decl.values();
    matches!(
        (values.next(), values.next()),
        (Some(ast::Expr::None(_) | ast::Expr::Auto(_)), None)
    )
}
