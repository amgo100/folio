//! Computed styles (SPEC §5.1, §5.2): a value for every property of a node,
//! stored as shared, reference-counted property groups.
//!
//! A computed style holds one [`PropertyGroup`] per group of the registry.
//! Groups are interned while a build is styled, so nodes with equal groups
//! share one allocation, and nodes with equal styles share one style. A
//! group that no rule touches for a node is not copied: it is the parent's
//! group when its properties inherit, and the initial group otherwise. Each
//! group carries its hash, and a second hash over its layout-affecting
//! properties only, so the style hashes in layout cache keys (SPEC §2.3)
//! cost one combination per group.

use super::builtin_id;
use std::any::Any;
use std::collections::{BTreeMap, HashMap, HashSet};
use std::fmt::{self, Debug, Formatter};
use std::hash::{DefaultHasher, Hash, Hasher};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex, OnceLock, PoisonError};

use ecow::EcoVec;
use folio_component::{Abs, Effect, Value};
use folio_syntax::SyntaxNode;

use super::props::{GroupId, PropId, Properties};
use super::rules::DeclValue;
use super::value::{Sizes, TokenScope, coerce, compute_sized as compute_value};

/// The computed value of a property.
#[derive(Debug, Clone, Eq, PartialEq, Hash)]
pub enum Computed {
    /// A value as plain data, with lengths absolute.
    Value(Value),
    /// A render template: the declaration that set it, which the template
    /// stage expands per element (SPEC §5.3).
    Template(SyntaxNode),
    /// The `content` of page furniture that holds graphic primitives, and
    /// its declaration ([`DeclValue::Drawn`], D-2058-1).
    Drawn(Value, SyntaxNode),
}

impl Computed {
    /// The value, unless it is a template.
    pub fn value(&self) -> Option<&Value> {
        match self {
            Self::Value(value) | Self::Drawn(value, _) => Some(value),
            Self::Template(_) => None,
        }
    }
}

/// The computed values of one property group, in slot order.
#[derive(Clone)]
pub struct PropertyGroup {
    group: GroupId,
    values: EcoVec<Computed>,
    hash: u64,
    layout_hash: u64,
    /// Whether a value is a render template, which the interner leaves out.
    has_template: bool,
}

impl PropertyGroup {
    fn new(props: &Properties, group: GroupId, values: EcoVec<Computed>) -> Self {
        let mut all = DefaultHasher::new();
        let mut layout = DefaultHasher::new();
        group.hash(&mut all);
        group.hash(&mut layout);
        for (id, value) in props.members(group).iter().zip(&values) {
            value.hash(&mut all);
            if props.get(*id).effect == Effect::Layout {
                value.hash(&mut layout);
            }
        }
        let has_template = values
            .iter()
            .any(|value| matches!(value, Computed::Template(_) | Computed::Drawn(..)));
        Self {
            group,
            values,
            hash: all.finish(),
            layout_hash: layout.finish(),
            has_template,
        }
    }

    /// The group.
    pub fn id(&self) -> GroupId {
        self.group
    }

    /// The values, in slot order.
    pub fn values(&self) -> &[Computed] {
        &self.values
    }

    /// A hash of every value.
    pub fn hash_value(&self) -> u64 {
        self.hash
    }

    /// A hash of the values of the layout-affecting properties: equal for
    /// groups that differ only in paint (SPEC §10.2).
    pub fn layout_hash(&self) -> u64 {
        self.layout_hash
    }
}

impl Debug for PropertyGroup {
    fn fmt(&self, f: &mut Formatter<'_>) -> fmt::Result {
        f.debug_struct("PropertyGroup")
            .field("group", &self.group)
            .field("values", &self.values)
            .finish()
    }
}

impl PartialEq for PropertyGroup {
    fn eq(&self, other: &Self) -> bool {
        self.hash == other.hash && self.group == other.group && self.values == other.values
    }
}

impl Eq for PropertyGroup {}

impl Hash for PropertyGroup {
    fn hash<H: Hasher>(&self, state: &mut H) {
        state.write_u64(self.hash);
    }
}

/// The computed style of a node: one shared group per property group.
/// Cloning it is one reference count.
#[derive(Clone)]
pub struct ComputedStyle(Arc<StyleData>);

struct StyleData {
    groups: Vec<Arc<PropertyGroup>>,
    /// The root font size, which `rem` lengths of the node's children are
    /// relative to (SPEC §4.4, D-1635-1).
    root: Abs,
    /// The tokens set for the node's subtree (SPEC §5.1, D-1636-1).
    scope: Option<Arc<TokenScope>>,
    hash: u64,
    layout_hash: u64,
    /// What layout derives from the style alone, made the first time it
    /// asks ([`ComputedStyle::derived`]).
    derived: OnceLock<Arc<dyn Any + Send + Sync>>,
}

impl ComputedStyle {
    fn new(groups: Vec<Arc<PropertyGroup>>, root: Abs, scope: Option<Arc<TokenScope>>) -> Self {
        let mut all = DefaultHasher::new();
        let mut layout = DefaultHasher::new();
        for group in &groups {
            all.write_u64(group.hash);
            layout.write_u64(group.layout_hash);
        }
        // Render templates resolve `rem` lengths at the root size, so it
        // is part of both hashes.
        root.hash(&mut all);
        root.hash(&mut layout);
        // The tokens set for the subtree change what the templates of the
        // nodes inside it draw.
        scope.hash(&mut all);
        scope.hash(&mut layout);
        Self(Arc::new(StyleData {
            groups,
            root,
            scope,
            hash: all.finish(),
            layout_hash: layout.finish(),
            derived: OnceLock::new(),
        }))
    }

    /// A value derived from this style alone by `make`: made once per
    /// style and kept with it, so that the blocks and revisions that share
    /// the style share it too. A style keeps one such value; another type
    /// is made afresh on every call.
    ///
    /// Every caller passes the same function of the style, which may read
    /// built-in properties only: [`Properties::new`] registers them first,
    /// so they have the same ids under every registry a style is read
    /// with. `make` must not ask for a derived value of the same style,
    /// which would wait on itself. Only [`BlockBox`](crate::layout::BlockBox)
    /// derives a value, so the one slot is enough and is private to the
    /// crate.
    pub(crate) fn derived<T: Any + Send + Sync>(&self, make: impl FnOnce() -> T) -> Arc<T> {
        let mut make = Some(make);
        let any = self.0.derived.get_or_init(|| match make.take() {
            Some(make) => Arc::new(make()),
            None => unreachable!("the cell is initialised once"),
        });
        match (Arc::clone(any).downcast::<T>(), make) {
            (Ok(value), _) => value,
            // The style keeps a value of another type: make this one.
            (Err(_), Some(make)) => Arc::new(make()),
            (Err(_), None) => unreachable!("a value made here has type `T`"),
        }
    }

    /// The computed value of a property.
    pub fn get(&self, props: &Properties, id: PropId) -> &Computed {
        let prop = props.get(id);
        &self.0.groups[prop.group.index()].values[prop.slot as usize]
    }

    /// The computed value of a property, unless it is a template.
    pub fn value(&self, props: &Properties, id: PropId) -> Option<&Value> {
        self.get(props, id).value()
    }

    /// A property group.
    pub fn group(&self, group: GroupId) -> &Arc<PropertyGroup> {
        &self.0.groups[group.index()]
    }

    /// The groups, by group index.
    pub fn groups(&self) -> &[Arc<PropertyGroup>] {
        &self.0.groups
    }

    /// The root font size, which `rem` lengths are relative to: the `doc`
    /// element's font size, or on a slide on another slide master than the
    /// deck's, that slide's (SPEC §4.4, D-1635-1).
    pub fn root_size(&self) -> Abs {
        self.0.root
    }

    /// This style with the tokens `scope` set for its subtree instead of
    /// its own: the parent a slide's furniture takes, so that the tokens
    /// the slide sets reach it (D-1638-1).
    pub(crate) fn with_scope(&self, scope: Option<Arc<TokenScope>>) -> Self {
        Self::new(self.0.groups.clone(), self.0.root, scope)
    }

    /// This style with `value` for the property `id`.
    pub(crate) fn with_value(&self, props: &Properties, id: PropId, value: Computed) -> Self {
        let prop = props.get(id);
        let mut groups = self.0.groups.clone();
        let mut values = groups[prop.group.index()].values.clone();
        values.make_mut()[prop.slot as usize] = value;
        groups[prop.group.index()] = Arc::new(PropertyGroup::new(props, prop.group, values));
        Self::new(groups, self.0.root, self.0.scope.clone())
    }

    /// The tokens the rules around the node set for its subtree, by name,
    /// with their values (SPEC §5.1, D-1636-1); `None` where none does.
    pub fn tokens(&self) -> Option<&Arc<TokenScope>> {
        self.0.scope.as_ref()
    }

    /// A hash of every value, cheap to read.
    pub fn hash_value(&self) -> u64 {
        self.0.hash
    }

    /// A hash of the layout-affecting values: what layout cache keys use
    /// (SPEC §2.3, §10.2).
    pub fn layout_hash(&self) -> u64 {
        self.0.layout_hash
    }

    /// Whether two styles are the same allocation.
    ///
    /// Only a shortcut for equality: which allocation a style is depends on
    /// the style runs before it ([`StyleInterner`]), so no output may read a
    /// style's or a group's address.
    pub fn ptr_eq(&self, other: &Self) -> bool {
        Arc::ptr_eq(&self.0, &other.0)
    }
}

impl Debug for ComputedStyle {
    fn fmt(&self, f: &mut Formatter<'_>) -> fmt::Result {
        write!(f, "ComputedStyle({:016x})", self.0.hash)
    }
}

impl PartialEq for ComputedStyle {
    fn eq(&self, other: &Self) -> bool {
        self.ptr_eq(other)
            || (self.0.hash == other.0.hash
                && self.0.root == other.0.root
                && self.0.scope == other.0.scope
                && self
                    .0
                    .groups
                    .iter()
                    .zip(&other.0.groups)
                    .all(|(a, b)| Arc::ptr_eq(a, b) || a == b))
    }
}

impl Eq for ComputedStyle {}

impl Hash for ComputedStyle {
    fn hash<H: Hasher>(&self, state: &mut H) {
        state.write_u64(self.0.hash);
    }
}

/// The property groups and computed styles of earlier style runs, shared
/// by every handle of the database (#622).
///
/// A style run shares equal groups and equal styles among its own nodes
/// (`Styler`). Without this, the groups of a run after an edit are new
/// allocations equal to the last run's, and salsa's comparison of the new
/// styled tree with the old one, which decides whether the stages after
/// it rerun, compares every value of every group. A run that looks up
/// what it has not made yet among the groups and styles of the runs
/// before it makes the unchanged ones the same allocations, which the
/// comparison checks by pointer.
///
/// It changes no output: a run takes an earlier group or style only in
/// place of one equal to it, made under the same property registry (whose
/// effects decide a group's layout hash), and nothing reads a group or a
/// style by its address. Groups that hold a render template, and the
/// styles that hold them, are left out, so that no syntax tree of an
/// earlier revision is kept alive. Entries no run has used in 1024 runs
/// are forgotten.
#[derive(Default)]
pub struct StyleInterner {
    /// What earlier runs made, by the property registry they ran under.
    registries: Mutex<HashMap<Properties, Arc<Mutex<Interned>>>>,
    /// The registries last asked for by a shared handle, found by its
    /// address without hashing the registry: a build styles each section
    /// by a query of its own, with a styler each ([`Styler::new_shared`]).
    /// The handles are held, so no other registry takes their address.
    recent: Mutex<Vec<(Arc<Properties>, Registry)>>,
    clock: AtomicU64,
}

/// The runs under one property registry ([`Interned`]), shared.
type Registry = Arc<Mutex<Interned>>;

/// The groups and styles of the runs under one property registry, each
/// with the run that last used it.
#[derive(Default)]
struct Interned {
    groups: HashMap<Arc<PropertyGroup>, u64>,
    styles: HashMap<ComputedStyle, u64>,
    /// What every styler of the registry starts from, made by the first.
    prepared: Option<Arc<Prepared>>,
}

/// The groups and styles a styler of part of a build used, which the
/// interner keeps ([`Styler::finish_nested`]).
#[derive(Debug, Clone, Default, Eq, PartialEq)]
pub(super) struct Used {
    groups: HashSet<Arc<PropertyGroup>>,
    styles: HashSet<ComputedStyle>,
}

/// What a [`Styler`] starts from, the same for every styler of a registry.
#[derive(Debug)]
struct Prepared {
    initial: ComputedStyle,
    initial_size: Abs,
    kinds: Arc<[GroupKind]>,
}

/// How many style runs an interned group or style may go unused before
/// [`StyleInterner`] forgets it: a long-lived world of many builds runs
/// several per build in every revision.
const INTERNED_MAX_AGE: u64 = 1024;

impl StyleInterner {
    /// The number of groups and styles it holds.
    pub fn len(&self) -> usize {
        lock(&self.registries)
            .values()
            .map(|interned| {
                let interned = lock(interned);
                interned.groups.len() + interned.styles.len()
            })
            .sum()
    }

    /// Whether it holds nothing.
    pub fn is_empty(&self) -> bool {
        self.len() == 0
    }

    /// What the runs under `props` made.
    fn registry(&self, props: &Properties) -> Arc<Mutex<Interned>> {
        let mut registries = lock(&self.registries);
        if let Some(interned) = registries.get(props) {
            return interned.clone();
        }
        let interned = Arc::new(Mutex::new(Interned::default()));
        registries.insert(props.clone(), interned.clone());
        interned
    }

    /// [`Self::registry`] for a shared handle of the registry, found by its
    /// address when one of the last few asked for it.
    fn registry_shared(&self, props: &Arc<Properties>) -> Arc<Mutex<Interned>> {
        if let Some((_, interned)) = lock(&self.recent)
            .iter()
            .find(|(held, _)| Arc::ptr_eq(held, props))
        {
            return interned.clone();
        }
        let interned = self.registry(props);
        let mut recent = lock(&self.recent);
        if recent.len() >= 4 {
            recent.remove(0);
        }
        recent.push((props.clone(), interned.clone()));
        interned
    }

    /// Records the groups and styles a run under `interned` used, and every
    /// 64th run forgets those not used lately.
    fn finish(
        &self,
        interned: &Mutex<Interned>,
        groups: HashSet<Arc<PropertyGroup>>,
        styles: HashSet<ComputedStyle>,
    ) {
        let now = self.clock.fetch_add(1, Ordering::Relaxed) + 1;
        self.record(interned, groups, styles, now);
        if now.is_multiple_of(64) {
            lock(&self.registries).retain(|_, interned| {
                let mut interned = lock(interned);
                interned
                    .groups
                    .retain(|_, used| *used + INTERNED_MAX_AGE >= now);
                interned
                    .styles
                    .retain(|_, used| *used + INTERNED_MAX_AGE >= now);
                !interned.groups.is_empty() || !interned.styles.is_empty()
            });
            // A registry forgotten is not found by its handle either.
            let registries = lock(&self.registries);
            lock(&self.recent).retain(|(_, interned)| {
                registries.values().any(|kept| Arc::ptr_eq(kept, interned))
            });
        }
    }

    /// Records the groups and styles a run under `interned` used, at
    /// `now`.
    fn record(
        &self,
        interned: &Mutex<Interned>,
        groups: HashSet<Arc<PropertyGroup>>,
        styles: HashSet<ComputedStyle>,
        now: u64,
    ) {
        let mut interned = lock(interned);
        for group in groups {
            interned.groups.insert(group, now);
        }
        for style in styles {
            interned.styles.insert(style, now);
        }
    }

    /// [`Self::finish`] for a run inside another, which records what it
    /// used without counting as a run of its own: a block that a query of
    /// its own styles is part of its build's run.
    fn finish_nested(
        &self,
        interned: &Mutex<Interned>,
        groups: HashSet<Arc<PropertyGroup>>,
        styles: HashSet<ComputedStyle>,
    ) {
        let now = self.clock.load(Ordering::Relaxed) + 1;
        self.record(interned, groups, styles, now);
    }
}

impl Debug for StyleInterner {
    fn fmt(&self, f: &mut Formatter<'_>) -> fmt::Result {
        write!(f, "StyleInterner({})", self.len())
    }
}

fn lock<T>(mutex: &Mutex<T>) -> std::sync::MutexGuard<'_, T> {
    mutex.lock().unwrap_or_else(PoisonError::into_inner)
}

/// Makes computed styles, sharing equal groups and equal styles.
pub(super) struct Styler<'a> {
    props: &'a Properties,
    /// The interner of earlier runs' groups and styles, and what the runs
    /// under this run's registry made, which this run looks up what it
    /// has not made yet in.
    interner: &'a StyleInterner,
    interned: Arc<Mutex<Interned>>,
    /// The groups and styles this run has used that the interner keeps,
    /// which it gives the interner when it finishes.
    used_groups: HashSet<Arc<PropertyGroup>>,
    used_styles: HashSet<ComputedStyle>,
    /// The groups and styles of `used_groups` and `used_styles` this run
    /// made since the last [`Self::publish`], which gives them to the
    /// interner.
    fresh: (Vec<Arc<PropertyGroup>>, Vec<ComputedStyle>),
    groups: HashSet<Arc<PropertyGroup>>,
    styles: HashSet<ComputedStyle>,
    initial: ComputedStyle,
    /// The font size `initial` resolves `em` lengths at.
    initial_size: Abs,
    /// The root size of styles computed without a parent
    /// ([`Self::set_root`]).
    root: Option<Abs>,
    /// Whether the nodes computed now are roots ([`Self::set_rooting`]).
    rooting: bool,
    font_size: PropId,
    /// `padding`, and the logical sides it outranks when declared with a
    /// higher priority (D-733-1).
    padding: (PropId, [PropId; 2]),
    /// What each group's properties have in common, by group index.
    kinds: Arc<[GroupKind]>,
}

/// What the properties of a group have in common, which decides where a
/// group that no declaration touches comes from.
#[derive(Debug, Copy, Clone)]
struct GroupKind {
    /// Every property inherits.
    all_inherit: bool,
    /// No property inherits.
    none_inherit: bool,
    /// A property that inherits has an initial value in `em`.
    em_inherited: bool,
    /// A property that does not inherit has an initial value in `em`.
    em_own: bool,
}

impl<'a> Styler<'a> {
    #[cfg(test)]
    pub(super) fn new(props: &'a Properties, interner: &'a StyleInterner) -> Self {
        Self::with_registry(props, interner, interner.registry(props))
    }

    /// [`Self::new`] for a shared handle of the registry, which the
    /// interner finds by its address ([`StyleInterner::registry_shared`]).
    pub(super) fn new_shared(props: &'a Arc<Properties>, interner: &'a StyleInterner) -> Self {
        Self::with_registry(props, interner, interner.registry_shared(props))
    }

    fn with_registry(
        props: &'a Properties,
        interner: &'a StyleInterner,
        interned: Arc<Mutex<Interned>>,
    ) -> Self {
        let prepared = lock(&interned).prepared.clone();
        let font_size = builtin_id!("font-size");
        let padding = (
            builtin_id!("padding"),
            [builtin_id!("padding-start"), builtin_id!("padding-end")],
        );
        if let Some(prepared) = prepared {
            let mut this = Self {
                props,
                interner,
                interned,
                used_groups: HashSet::new(),
                used_styles: HashSet::new(),
                fresh: (Vec::new(), Vec::new()),
                groups: HashSet::new(),
                styles: HashSet::new(),
                initial: prepared.initial.clone(),
                initial_size: prepared.initial_size,
                root: None,
                rooting: false,
                font_size,
                padding,
                kinds: prepared.kinds.clone(),
            };
            // The initial style is this run's, as if made here.
            for group in &prepared.initial.0.groups {
                this.groups.insert(group.clone());
                if !group.has_template {
                    this.used_groups.insert(group.clone());
                }
            }
            this.styles.insert(prepared.initial.clone());
            // As `style` leaves out a style that holds a template.
            if !prepared
                .initial
                .0
                .groups
                .iter()
                .any(|group| group.has_template)
            {
                this.used_styles.insert(prepared.initial.clone());
            }
            return this;
        }
        let mut this = Self {
            props,
            interner,
            interned,
            used_groups: HashSet::new(),
            used_styles: HashSet::new(),
            fresh: (Vec::new(), Vec::new()),
            groups: HashSet::new(),
            styles: HashSet::new(),
            initial: ComputedStyle::new(Vec::new(), Abs::pt(11.0), None),
            root: None,
            rooting: false,
            initial_size: Abs::pt(11.0),
            font_size,
            padding,
            kinds: (0..props.group_count())
                .map(|g| {
                    let members = props.members(GroupId(g as u16));
                    let all = |f: &dyn Fn(PropId) -> bool| members.iter().all(|&id| f(id));
                    let any = |f: &dyn Fn(PropId) -> bool| members.iter().any(|&id| f(id));
                    let inherited = |id: PropId| props.get(id).inherited;
                    let em = |id: PropId| has_em(&props.get(id).initial);
                    GroupKind {
                        all_inherit: all(&inherited),
                        none_inherit: all(&|id| !inherited(id)),
                        em_inherited: any(&|id| em(id) && inherited(id)),
                        em_own: any(&|id| em(id) && !inherited(id)),
                    }
                })
                .collect(),
        };
        let size = match &props.get(font_size).initial {
            Value::Length(size) => *size,
            _ => Abs::pt(11.0),
        };
        this.initial_size = size;
        let groups = (0..props.group_count())
            .map(|g| {
                let group = GroupId(g as u16);
                let values = props
                    .members(group)
                    .iter()
                    .map(|&id| {
                        let initial = &props.get(id).initial;
                        Computed::Value(resolve_em(initial, size))
                    })
                    .collect();
                this.group(PropertyGroup::new(props, group, values))
            })
            .collect();
        this.initial = this.style(groups, size, None);
        lock(&this.interned).prepared = Some(Arc::new(Prepared {
            initial: this.initial.clone(),
            initial_size: this.initial_size,
            kinds: this.kinds.clone(),
        }));
        this
    }

    fn group(&mut self, group: PropertyGroup) -> Arc<PropertyGroup> {
        if let Some(shared) = self.groups.get(&group) {
            return shared.clone();
        }
        let group = if group.has_template {
            Arc::new(group)
        } else {
            let earlier = lock(&self.interned)
                .groups
                .get_key_value(&group)
                .map(|(earlier, _)| earlier.clone());
            let group = match earlier {
                Some(earlier) => earlier,
                None => {
                    let group = Arc::new(group);
                    self.fresh.0.push(group.clone());
                    group
                }
            };
            self.used_groups.insert(group.clone());
            group
        };
        self.groups.insert(group.clone());
        group
    }

    fn style(
        &mut self,
        groups: Vec<Arc<PropertyGroup>>,
        root: Abs,
        scope: Option<Arc<TokenScope>>,
    ) -> ComputedStyle {
        let style = ComputedStyle::new(groups, root, scope);
        if let Some(shared) = self.styles.get(&style) {
            return shared.clone();
        }
        let style = if style.0.groups.iter().any(|group| group.has_template) {
            style
        } else {
            let earlier = lock(&self.interned)
                .styles
                .get_key_value(&style)
                .map(|(earlier, _)| earlier.clone());
            let style = match earlier {
                // An earlier style's groups, which may have aged out of the
                // interner, are this run's too, so that the styles it makes
                // from them share them.
                Some(earlier) => {
                    for group in &earlier.0.groups {
                        if !self.groups.contains(group) {
                            self.groups.insert(group.clone());
                            self.used_groups.insert(group.clone());
                        }
                    }
                    earlier
                }
                None => {
                    self.fresh.1.push(style.clone());
                    style
                }
            };
            self.used_styles.insert(style.clone());
            style
        };
        self.styles.insert(style.clone());
        style
    }

    /// Gives the interner the groups and styles this run used.
    pub(super) fn finish(self) {
        self.interner
            .finish(&self.interned, self.used_groups, self.used_styles);
    }

    /// Gives the interner the groups and styles made since the last call,
    /// so that the stylers of a build's blocks, which queries of their own
    /// run ([`Self::finish_nested`]), share them while this one runs.
    pub(super) fn publish(&mut self) {
        if self.fresh.0.is_empty() && self.fresh.1.is_empty() {
            return;
        }
        let (groups, styles) = std::mem::take(&mut self.fresh);
        self.interner.finish_nested(
            &self.interned,
            groups.into_iter().collect(),
            styles.into_iter().collect(),
        );
    }

    /// [`Self::finish`] for a styler of part of a build, which another
    /// finishes: what it used is recorded now, and given back for the
    /// build's styler to take in ([`Self::take_in`]), each time it reuses
    /// the part, so that it is kept as long as the build's runs use it.
    pub(super) fn finish_nested(self) -> Used {
        let used = Used {
            groups: self.used_groups.clone(),
            styles: self.used_styles.clone(),
        };
        self.interner
            .finish_nested(&self.interned, self.used_groups, self.used_styles);
        used
    }

    /// Takes in what a styler of part of the build used
    /// ([`Self::finish_nested`]), as if this run had used it: it is shared
    /// by this run's styles and recorded when this run finishes.
    pub(super) fn take_in(&mut self, used: &Used) {
        for group in &used.groups {
            self.groups.insert(group.clone());
            self.used_groups.insert(group.clone());
        }
        for style in &used.styles {
            self.styles.insert(style.clone());
            self.used_styles.insert(style.clone());
        }
    }

    /// `style` with the values of the properties `ids` taken from `from`:
    /// a parent made of two, such as the document's style with the
    /// language and font of a note's anchor (SPEC §7.8).
    pub(super) fn adopt(
        &mut self,
        style: &ComputedStyle,
        from: &ComputedStyle,
        ids: &[PropId],
    ) -> ComputedStyle {
        let props = self.props;
        let mut groups = style.0.groups.clone();
        let mut changed = false;
        for &id in ids {
            let prop = props.get(id);
            let (group, slot) = (prop.group, prop.slot as usize);
            let value = from.get(props, id);
            if groups[group.index()].values[slot] == *value {
                continue;
            }
            let mut values = groups[group.index()].values.clone();
            values.make_mut()[slot] = value.clone();
            groups[group.index()] = self.group(PropertyGroup::new(props, group, values));
            changed = true;
        }
        if !changed {
            return style.clone();
        }
        self.style(groups, style.root_size(), style.0.scope.clone())
    }

    /// `style` with the property `id` at its initial value.
    pub(super) fn reset(&mut self, style: &ComputedStyle, id: PropId) -> ComputedStyle {
        let initial = self.initial.clone();
        self.adopt(style, &initial, &[id])
    }

    /// Makes the nodes computed next roots of `rem` lengths, whatever
    /// their parent, as a slide on another slide master than the deck's
    /// is (D-1635-1), or ends that.
    pub(super) fn set_rooting(&mut self, rooting: bool) {
        self.rooting = rooting;
    }

    /// Whether the nodes computed now are roots ([`Self::set_rooting`]).
    pub(super) fn rooting(&self) -> bool {
        self.rooting
    }

    /// The style of a node with a parent's style and the declarations that
    /// apply to it, lowest priority first: a later declaration of a
    /// property replaces an earlier one. A value that does not fit its
    /// property is left out; the caller checks values that a stylesheet did
    /// not.
    pub(super) fn compute<'d>(
        &mut self,
        parent: Option<&ComputedStyle>,
        decls: impl IntoIterator<Item = (PropId, &'d DeclValue)>,
    ) -> ComputedStyle {
        let scope = parent.and_then(|p| p.0.scope.clone());
        self.compute_in(parent, decls, scope)
    }

    /// [`Self::compute`] for a node whose subtree has the tokens `scope`
    /// set, rather than its parent's (D-1636-1). The declarations' values
    /// are those at the node already.
    pub(super) fn compute_in<'d>(
        &mut self,
        parent: Option<&ComputedStyle>,
        decls: impl IntoIterator<Item = (PropId, &'d DeclValue)>,
        scope: Option<Arc<TokenScope>>,
    ) -> ComputedStyle {
        let props = self.props;
        // Each property's winning declaration, with its rank.
        let mut cascaded: BTreeMap<PropId, (usize, &DeclValue)> = decls
            .into_iter()
            .enumerate()
            .map(|(rank, (id, decl))| (id, (rank, decl)))
            .collect();
        let base = parent.unwrap_or(&self.initial).clone();

        // The font size first: `em` lengths of the node are relative to it,
        // and those of its font size to the parent's. `rem` lengths are
        // relative to the parent's root size. A node without a parent is a
        // root, unless the walk gives it a root size ([`Self::set_root`]),
        // as for pages, and so is a node the walk makes one
        // ([`Self::set_rooting`]): as in CSS, a root's font size takes
        // `rem` at the root size around it (the initial size where there
        // is none), and its other properties at its own font size.
        let parent_size = self.size_of(&base);
        let parent_root = match parent {
            Some(parent) => parent.root_size(),
            None => self.root.unwrap_or(self.initial_size),
        };
        let size = match cascaded.get(&self.font_size) {
            Some((_, DeclValue::Value(value))) => match compute_value(
                value,
                Sizes {
                    font: parent_size,
                    root: parent_root,
                },
            ) {
                Ok(Value::Length(size)) => size,
                _ => parent_size,
            },
            _ => parent_size,
        };
        let root = if self.rooting || (parent.is_none() && self.root.is_none()) {
            size
        } else {
            parent_root
        };
        let sizes = Sizes { font: size, root };

        // `padding` sets every side, so where it outranks `padding-start`
        // or `padding-end` it sets that side too, as CSS's physical and
        // logical sides cascade together (D-733-1); a `padding` left out at
        // this font size sets nothing.
        let (padding, logical) = self.padding;
        if let Some(&(rank, decl)) = cascaded.get(&padding)
            && self.fits_at(padding, decl, sizes)
        {
            for side in logical {
                if cascaded.get(&side).is_some_and(|&(other, _)| other < rank) {
                    cascaded.remove(&side);
                }
            }
        }

        let mut touched_groups = vec![false; props.group_count()];
        for &id in cascaded.keys() {
            touched_groups[props.get(id).group.index()] = true;
        }
        let mut groups = Vec::with_capacity(props.group_count());
        for (g, &touched) in touched_groups.iter().enumerate() {
            let group = GroupId(g as u16);
            let members = props.members(group);
            let GroupKind {
                all_inherit,
                none_inherit,
                em_inherited,
                em_own,
            } = self.kinds[g];
            // An initial value in `em` is relative to the node's own font
            // size, so a group that falls back to one cannot be shared
            // when the size differs from the initial style's.
            let em_initial =
                size != self.initial_size && (em_own || (em_inherited && parent.is_none()));
            // The group the node has where no declaration touches it: the
            // parent's, or the initial one.
            let untouched = if em_initial {
                None
            } else if all_inherit || parent.is_none() {
                Some(base.group(group))
            } else if none_inherit {
                Some(self.initial.group(group))
            } else {
                None
            };
            if let Some(untouched) = untouched {
                // Only the declared values can differ from it, and a group
                // whose declarations set the values it has anyway is the
                // same group, shared without hashing it again.
                let mut values = untouched.values.clone();
                let mut changed = false;
                if touched {
                    for (slot, &id) in members.iter().enumerate() {
                        let Some(&(_, decl)) = cascaded.get(&id) else {
                            continue;
                        };
                        let value = self.declared(id, decl, parent, sizes);
                        if values[slot] != value {
                            values.make_mut()[slot] = value;
                            changed = true;
                        }
                    }
                }
                groups.push(if changed {
                    self.group(PropertyGroup::new(props, group, values))
                } else {
                    untouched.clone()
                });
                continue;
            }
            let mut values = EcoVec::with_capacity(members.len());
            for &id in members {
                values.push(match cascaded.get(&id) {
                    Some(&(_, decl)) => self.declared(id, decl, parent, sizes),
                    None => self.fallback(id, parent, size),
                });
            }
            groups.push(self.group(PropertyGroup::new(props, group, values)));
        }
        if base.root_size() == root
            && base.0.scope == scope
            && groups
                .iter()
                .zip(base.groups())
                .all(|(a, b)| Arc::ptr_eq(a, b))
        {
            return base;
        }
        self.style(groups, root, scope)
    }

    /// Sets the root size of the styles computed without a parent, such
    /// as the pages', to the document's (D-1635-1); `None` makes such a
    /// style its own root.
    pub(super) fn set_root(&mut self, root: Option<Abs>) {
        self.root = root;
    }

    /// Whether a declaration computes to a value of its property at a font
    /// size, rather than falling back as if it were not declared.
    fn fits_at(&self, id: PropId, decl: &DeclValue, sizes: Sizes) -> bool {
        let prop = self.props.get(id);
        match decl {
            DeclValue::Template(_) => true,
            DeclValue::Value(value) | DeclValue::Drawn(value, _) => compute_value(value, sizes)
                .is_ok_and(|v| prop.ty.accepts(&coerce(v, &prop.ty, true))),
        }
    }

    /// The computed value of a declared property at a font size. A value
    /// that does not fit its property falls back as if it were not
    /// declared. The font size itself is `size`, which already holds that
    /// fallback, the parent's size, where the declared one is not a length.
    fn declared(
        &self,
        id: PropId,
        decl: &DeclValue,
        parent: Option<&ComputedStyle>,
        sizes: Sizes,
    ) -> Computed {
        let prop = self.props.get(id);
        let size = sizes.font;
        match decl {
            DeclValue::Template(node) => Computed::Template(node.clone()),
            DeclValue::Value(_) if id == self.font_size => Computed::Value(Value::Length(size)),
            DeclValue::Value(value) | DeclValue::Drawn(value, _) => {
                match compute_value(value, sizes) {
                    Ok(v) => {
                        let v = coerce(v, &prop.ty, true);
                        if prop.ty.accepts(&v) {
                            match decl {
                                DeclValue::Drawn(_, node) => Computed::Drawn(v, node.clone()),
                                _ => Computed::Value(v),
                            }
                        } else {
                            self.fallback(id, parent, size)
                        }
                    }
                    Err(_) => self.fallback(id, parent, size),
                }
            }
        }
    }

    /// Whether a declaration's value fits its property, so that a style
    /// takes it rather than the parent's or the initial value
    /// ([`Self::declared`]). A value with `em` lengths is taken as fitting
    /// at any font size.
    pub(super) fn fits(&self, id: PropId, decl: &DeclValue) -> bool {
        match decl {
            DeclValue::Template(_) => true,
            DeclValue::Value(value) | DeclValue::Drawn(value, _) => {
                compute_value(value, Sizes::root(Abs::pt(11.0))).is_ok_and(|v| {
                    self.props
                        .get(id)
                        .ty
                        .accepts(&coerce(v, &self.props.get(id).ty, true))
                })
            }
        }
    }

    /// The font size of a style, which `em` lengths are relative to.
    fn size_of(&self, style: &ComputedStyle) -> Abs {
        match style.value(self.props, self.font_size) {
            Some(Value::Length(size)) => *size,
            _ => Abs::pt(11.0),
        }
    }

    /// The value of a property that no declaration sets: the parent's if
    /// it inherits and there is a parent, the initial value otherwise, with
    /// `em` lengths relative to the node's font size.
    fn fallback(&self, id: PropId, parent: Option<&ComputedStyle>, size: Abs) -> Computed {
        let prop = self.props.get(id);
        match parent {
            Some(parent) if prop.inherited => parent.get(self.props, id).clone(),
            _ if size != self.initial_size && has_em(&prop.initial) => {
                Computed::Value(resolve_em(&prop.initial, size))
            }
            _ => self.initial.get(self.props, id).clone(),
        }
    }
}

/// Whether a value holds `em` lengths.
fn has_em(value: &Value) -> bool {
    match value {
        Value::Em(_) => true,
        Value::Array(items) => items.iter().any(has_em),
        _ => false,
    }
}

/// Makes `em` lengths of an initial value absolute.
fn resolve_em(value: &Value, size: Abs) -> Value {
    match value {
        Value::Em(em) => Value::Length(em.at(size)),
        Value::Array(items) => Value::Array(items.iter().map(|v| resolve_em(v, size)).collect()),
        other => other.clone(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A style run starts from the groups and styles of the runs before
    /// it, so that the equal ones are the same allocations and salsa's
    /// comparison of a restyled tree checks them by pointer (#622).
    #[test]
    fn runs_share_groups_and_styles_through_the_interner() {
        let props = Properties::new(None, std::iter::empty());
        let interner = StyleInterner::default();
        let first = Styler::new(&props, &interner);
        let initial = first.initial.clone();
        first.finish();
        assert!(!interner.is_empty());
        let second = Styler::new(&props, &interner);
        assert!(second.initial.ptr_eq(&initial));
        second.finish();

        // A run with an interner of its own makes equal, not shared, styles.
        let other = StyleInterner::default();
        let fresh = Styler::new(&props, &other);
        assert!(fresh.initial == initial && !fresh.initial.ptr_eq(&initial));
    }

    /// Groups and styles no run has used lately are forgotten.
    #[test]
    fn the_interner_forgets_what_no_run_uses() {
        let props = Properties::new(None, std::iter::empty());
        let interner = StyleInterner::default();
        Styler::new(&props, &interner).finish();
        let held = interner.len();
        assert!(held > 0);
        // Runs that use nothing let every entry age out.
        let interned = interner.registry(&props);
        for _ in 0..=INTERNED_MAX_AGE + 64 {
            interner.finish(&interned, HashSet::new(), HashSet::new());
        }
        assert!(interner.is_empty());
    }

    /// A value derived from a style is made once and shared by every clone
    /// of the style; a value of another type is made on every call.
    #[test]
    fn a_derived_value_is_made_once_per_style() {
        let props = Properties::new(None, std::iter::empty());
        let interner = StyleInterner::default();
        let styler = Styler::new(&props, &interner);
        let style = styler.initial.clone();
        styler.finish();
        let made = std::cell::Cell::new(0);
        let make = || {
            made.set(made.get() + 1);
            7_u32
        };
        let first = style.derived(make);
        let second = style.clone().derived(make);
        assert!(Arc::ptr_eq(&first, &second) && *first == 7 && made.get() == 1);
        assert_eq!(*style.derived(|| "other"), "other");
        assert_eq!(*style.derived(|| "other"), "other");
        assert!(Arc::ptr_eq(&style.derived(make), &first) && made.get() == 1);
    }
}
