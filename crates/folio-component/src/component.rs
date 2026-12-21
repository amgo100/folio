//! Components and their manifests (SPEC §3, §3.5, §3.6).

use ecow::{EcoString, EcoVec};

use crate::aggregate::{AggregateDecl, ComputedFieldDecl, LintReads};
use crate::container::{ContainerDecl, LayoutContainer};
use crate::element::{ElementSchema, LocaleString};
use crate::export::ExportBlock;
use crate::face::FaceDecl;
use crate::furniture::{FurnitureDecl, PageView};
use crate::graphic::{GeneratorDecl, Graphic, GraphicCx};
use crate::instance::{Instance, InstanceTree};
use crate::lint::LintDiagnostic;
use crate::mapping::MappingDecl;
use crate::names::{ComponentName, Name, Target};
use crate::property::PropertyDecl;
use crate::reference::{ReferenceDecl, ReferenceInput, ReferenceSet};
use crate::runtime::{RuntimeBehaviour, RuntimeDecl};
use crate::slide::SlideDecl;
use crate::state::StateDecl;
use crate::template::TemplateDecl;
use crate::value::Value;

/// The version of the component interface that this crate defines. A
/// component declares the version it targets (`folio-component = "1"`); the
/// interface stays stable across the compiler versions that support it
/// (SPEC §3.5).
pub const INTERFACE_VERSION: u32 = 1;

/// The interface versions this compiler can host.
pub const SUPPORTED_INTERFACES: &[u32] = &[INTERFACE_VERSION];

/// A component: a versioned unit that adds elements, properties and
/// templates through the extension points (SPEC §3).
///
/// Everything a component hands over is plain data with no references into
/// the core, so the same interface can later be served by a WebAssembly
/// component (SPEC §3.4). Calls must be pure and deterministic (SPEC §3.5):
/// the core may call them any number of times and caches the results.
pub trait Component: Send + Sync {
    /// The component's name, version, interface version and targets.
    fn manifest(&self) -> ComponentManifest;

    /// What the component adds through the element, property, default
    /// stylesheet and template extension points.
    fn declarations(&self) -> Declarations;

    /// The component's lints (SPEC §3.2): checks over the instances of its
    /// own elements in a build. The core calls it once per build and view,
    /// and shows what it returns like its own diagnostics. A component
    /// without lints keeps the default, which finds nothing.
    fn lint(&self, view: &InstanceTree) -> EcoVec<LintDiagnostic> {
        let _ = view;
        EcoVec::new()
    }

    /// The value of one of the component's aggregates (SPEC §3.2), named
    /// as [`Declarations::aggregates`] declares it, over the instances of
    /// its elements: a number, a string or another plain value. The view
    /// holds only the fields the aggregate reads; in a numbering group it
    /// is made from the group's common tree. The core calls it once per
    /// view and caches the result. `None` for a name it does not know;
    /// a component without aggregates keeps the default.
    fn aggregate(&self, name: &str, view: &InstanceTree) -> Option<Value> {
        let _ = (name, view);
        None
    }

    /// The value of a computed field of one of the component's elements
    /// (SPEC §3.2), as [`Declarations::computed_fields`] declares it, for
    /// one instance: `instance` is its view, with its parts, holding only
    /// the fields the declaration reads. The core calls it once per view
    /// and caches the result. `None` leaves the field unset; a component
    /// without computed fields keeps the default.
    fn compute(&self, element: &str, field: &str, instance: &Instance) -> Option<Value> {
        let _ = (element, field, instance);
        None
    }

    /// The text of the instances of one of the component's reference-text
    /// declarations (SPEC §3.2, D-1586-1), named as
    /// [`Declarations::references`] declares it, in a build: the text of
    /// each inline instance and the entries of each block instance, from
    /// all the instances, the data files they name, the document's
    /// language and the declared properties' values. The core calls it
    /// once per build, in Resolve. `None` for a name it does not know; a
    /// component without reference text keeps the default.
    fn references(&self, name: &str, input: &ReferenceInput) -> Option<ReferenceSet> {
        let _ = (name, input);
        None
    }

    /// The component's own output for one instance of one of its elements
    /// on a target it maps the element to itself (SPEC §3.2, §3.5;
    /// decision D-92-1): ordinary content that the core's writers write,
    /// where [`ExportBlock::Part`] places a part of the instance as the
    /// core writes it. `instance` is the instance's view: its fields that
    /// are not content, and a part for each content field, slot and body
    /// its schema declares, named but without children (the core writes a
    /// part's content where [`ExportBlock::Part`] places it). The core
    /// calls it for each instance of a build whose target the element's
    /// mapping names ([`crate::MAPPED_TARGETS`] among them), and caches the
    /// results per build. `None`, the default, writes the instance as its
    /// fallback would (SPEC §3.5); a missing mapping never fails a build.
    fn export(
        &self,
        element: &str,
        target: Target,
        instance: &Instance,
    ) -> Option<EcoVec<ExportBlock>> {
        let _ = (element, target, instance);
        None
    }

    /// One of the component's layout containers (SPEC §3.3), named as
    /// [`Declarations::containers`] declares it. `None` for a name it does
    /// not know; a component without containers keeps the default.
    fn layout_container(&self, name: &str) -> Option<&dyn LayoutContainer> {
        let _ = name;
        None
    }

    /// The text of one of the component's page-furniture functions (SPEC
    /// §3.2, §7.8), named as [`Declarations::furniture`] declares it, for
    /// the page `page`; `None` prints nothing. It is pure, as every call of
    /// a component is (SPEC §3.5).
    fn furniture(&self, name: &str, page: &PageView) -> Option<EcoString> {
        let _ = (name, page);
        None
    }

    /// The drawing of an instance of one of the component's generator
    /// elements (SPEC §3.2), named as [`Declarations::generators`] declares
    /// it: graphic primitives computed from the instance's fields and its
    /// children's, which `instance` holds with every field that has a plain
    /// value. `cx` gives the computed values of the properties the
    /// generator declares, samples the functions its children hold and
    /// measures text. The core calls it in the Style stage, once the
    /// instance's style is computed, and an instance whose view, functions,
    /// declared property values, fonts and shown children are unchanged is
    /// not drawn again (SPEC §3.2).
    /// `None` for an element it does not draw; a component without
    /// generators keeps the default.
    fn generate(
        &self,
        element: &str,
        instance: &Instance,
        cx: &mut dyn GraphicCx,
    ) -> Option<Graphic> {
        let _ = (element, instance, cx);
        None
    }

    /// The runtime behaviour of one of the component's dynamic elements
    /// (SPEC §3.2, §10.5), as [`Declarations::runtime`] declares them.
    /// `None` for an element without one; a component without dynamic
    /// elements keeps the default.
    fn runtime(&self, element: &str) -> Option<&dyn RuntimeBehaviour> {
        let _ = element;
        None
    }

    /// The data in a file of one of the component's formats (SPEC §3.2),
    /// named as [`Declarations::importers`] declares it, from the file's
    /// bytes: plain values, such as an array of rows, which the core gives
    /// the script that read it. Like every call of a component it is pure
    /// (SPEC §3.5): the bytes are all it reads, and the core reads the
    /// file, tracks it as an input of the build and keeps the result while
    /// the file is unchanged. `None` for a format it does not read; a
    /// component without importers keeps the default.
    fn import(&self, format: &str, bytes: &[u8]) -> Option<Result<Value, crate::ImportError>> {
        let _ = (format, bytes);
        None
    }

    /// The answer of one of the component's maths functions (SPEC §3.2,
    /// §8.4), named as [`Declarations::math_functions`] declares it, to a
    /// call's arguments, read by the kinds of its parameters: the nodes the
    /// formula holds in the call's place and what speech says for them, or
    /// why it refuses the call. Like every call of a component it is pure
    /// (SPEC §3.5): the arguments are all it reads. `None` for a function
    /// it does not declare; a component without maths functions keeps the
    /// default.
    fn math(
        &self,
        name: &str,
        args: &crate::MathArgs,
    ) -> Option<Result<crate::MathOutput, crate::MathError>> {
        let _ = (name, args);
        None
    }

    /// The answer of one of the component's maths functions, as
    /// [`Component::math`] gives it, by a function that also reads what
    /// the components in use declare ([`ComponentsCx`]): the units
    /// component reads every component's units, prefixes and constants
    /// (D-1584-1). The core calls this; its default calls
    /// [`Component::math`], which a function that reads nothing else
    /// implements. Still pure: the context is plain data, the same for
    /// every call of one project's components.
    fn math_in(
        &self,
        name: &str,
        args: &crate::MathArgs,
        cx: &ComponentsCx,
    ) -> Option<Result<crate::MathOutput, crate::MathError>> {
        let _ = cx;
        self.math(name, args)
    }

    /// Problems with what the components in use declare that this
    /// component reads (SPEC §3.2), as the core reports them on every
    /// build, at the manifest's entry of the component each names: the
    /// units component's clashes in the unit registry. A component that
    /// reads nothing of the others keeps the default, which finds none.
    fn check_components(&self, cx: &ComponentsCx) -> EcoVec<ComponentIssue> {
        let _ = cx;
        EcoVec::new()
    }
}

/// What a component may read of the components a project uses (SPEC
/// §3.2): each one's name and declarations, in registration order, with a
/// key that changes whenever any of them does, by which a component may
/// keep what it makes of them between calls.
#[derive(Debug, Clone)]
pub struct ComponentsCx {
    components: std::sync::Arc<[(ComponentName, Declarations)]>,
    key: u64,
}

impl ComponentsCx {
    /// The context of these components.
    pub fn new(components: impl IntoIterator<Item = (ComponentName, Declarations)>) -> Self {
        use std::hash::{Hash, Hasher};
        let components: std::sync::Arc<[(ComponentName, Declarations)]> =
            components.into_iter().collect();
        // SipHash with fixed keys: the same on every run and platform.
        #[allow(deprecated)]
        let mut hasher = std::hash::SipHasher::new();
        components.hash(&mut hasher);
        Self {
            components,
            key: hasher.finish(),
        }
    }

    /// The components in use and their declarations, in registration
    /// order.
    pub fn components(&self) -> impl Iterator<Item = (&ComponentName, &Declarations)> {
        self.components.iter().map(|(name, decls)| (name, decls))
    }

    /// A hash of every component's name and declarations.
    pub fn key(&self) -> u64 {
        self.key
    }
}

impl PartialEq for ComponentsCx {
    fn eq(&self, other: &Self) -> bool {
        self.key == other.key
            && (std::sync::Arc::ptr_eq(&self.components, &other.components)
                || self.components == other.components)
    }
}

impl Eq for ComponentsCx {}

impl Default for ComponentsCx {
    fn default() -> Self {
        Self::new([])
    }
}

/// A problem [`Component::check_components`] finds in what a component
/// declares: the component it is about and what is wrong.
#[derive(Debug, Clone, Eq, PartialEq, Hash)]
#[non_exhaustive]
pub struct ComponentIssue {
    /// The component whose declaration it is about, at whose entry in the
    /// manifest the core reports it.
    pub component: ComponentName,
    /// The diagnostic code: `unit-registry`.
    pub code: EcoString,
    /// What is wrong: `unit \`ly\` of \`astro\` is already a unit`.
    pub message: EcoString,
}

impl ComponentIssue {
    /// An issue with a code and a message.
    pub fn new(
        component: ComponentName,
        code: impl Into<EcoString>,
        message: impl Into<EcoString>,
    ) -> Self {
        Self {
            component,
            code: code.into(),
            message: message.into(),
        }
    }
}

/// What identifies a component and what it supports.
#[derive(Debug, Clone, Eq, PartialEq, Hash)]
#[non_exhaustive]
pub struct ComponentManifest {
    /// The component's name: `exam`, `@school/house`. It also gives the
    /// namespace that qualifies its elements and properties
    /// ([`ComponentName::namespace`]).
    pub name: ComponentName,
    /// The component's own version. First-party components carry the
    /// compiler's version (SPEC §2.2).
    pub version: semver::Version,
    /// The interface version the component targets: [`INTERFACE_VERSION`].
    pub interface: u32,
    /// The targets the component maps its elements to, unless an element's
    /// [`MappingDecl`] names others. On any other target the core falls
    /// back to a generic mapping, then a placeholder with a warning; a
    /// missing mapping never fails a build (SPEC §3.5). PDF and live are
    /// laid out by the core whatever the list holds
    /// ([`crate::MAPPED_TARGETS`]).
    pub targets: EcoVec<Target>,
    /// Whether the component relies on local overrides (SPEC §5.5): a
    /// strict project that uses one declared [`Formatting::Local`] is
    /// warned, unless it allows local packages. [`Formatting::Strict`]
    /// unless [`Self::with_formatting`] says otherwise.
    pub formatting: Formatting,
}

/// Whether a component's elements and default stylesheet rely on local
/// overrides in content (SPEC §5.5).
#[derive(Debug, Copy, Clone, Default, Eq, PartialEq, Hash)]
#[non_exhaustive]
pub enum Formatting {
    /// Its look comes from stylesheets alone, as a strict project's does.
    #[default]
    Strict,
    /// It relies on local overrides.
    Local,
}

impl ComponentManifest {
    /// The manifest of a component with a name, version and targets, that
    /// targets this crate's [`INTERFACE_VERSION`].
    pub fn new(
        name: ComponentName,
        version: semver::Version,
        targets: impl IntoIterator<Item = Target>,
    ) -> Self {
        Self {
            name,
            version,
            interface: INTERFACE_VERSION,
            targets: targets.into_iter().collect(),
            formatting: Formatting::Strict,
        }
    }

    /// The manifest, with whether the component relies on local overrides.
    pub fn with_formatting(mut self, formatting: Formatting) -> Self {
        self.formatting = formatting;
        self
    }

    /// The namespace of the component's elements and properties.
    pub fn namespace(&self) -> Name {
        self.name.namespace()
    }
}

/// What a component adds through the element, property, default stylesheet
/// and template extension points (SPEC §3.2).
#[derive(Debug, Clone, Default, Eq, PartialEq, Hash)]
#[non_exhaustive]
pub struct Declarations {
    /// Element schemas.
    pub elements: EcoVec<ElementSchema>,
    /// Stylesheet properties.
    pub properties: EcoVec<PropertyDecl>,
    /// Default and named render templates for the component's elements.
    pub templates: EcoVec<TemplateDecl>,
    /// Words the component's elements generate, per language.
    pub locale_strings: EcoVec<LocaleString>,
    /// The component's default stylesheet (SPEC §3.2, §5.1), as source text
    /// in the stylesheet language: the default look of its elements, with
    /// `@variant` and `@target` blocks where it varies.
    ///
    /// Its rules rank below every stylesheet of a project, `@variant` and
    /// `@target` blocks included. Unqualified names in it resolve to the
    /// component's own elements and properties first, then to the built-in
    /// ones, whatever the project's lockfile binds; another component's
    /// names must be qualified. It may not `@import`.
    pub stylesheet: Option<EcoString>,
    /// The component's aggregates (SPEC §3.2), each with the fields it
    /// reads.
    pub aggregates: EcoVec<AggregateDecl>,
    /// The fields of its elements that it computes (SPEC §3.2), each with
    /// the fields it reads.
    pub computed_fields: EcoVec<ComputedFieldDecl>,
    /// The fields its lints read (SPEC §3.5); every field when not set.
    pub lint_reads: LintReads,
    /// The component's layout containers (SPEC §3.3), each with the
    /// property that opens it.
    pub containers: EcoVec<ContainerDecl>,
    /// The component's page-furniture functions (SPEC §3.2, §7.8), which
    /// headers and footers call in `content`.
    pub furniture: EcoVec<FurnitureDecl>,
    /// The component's faces (SPEC §3.2, §10.5), which a stylesheet's
    /// `face` chooses for the drawing of a dynamic element.
    pub faces: EcoVec<FaceDecl>,
    /// The component's graphic generators (SPEC §3.2): the elements whose
    /// instances it draws.
    pub generators: EcoVec<GeneratorDecl>,
    /// The target mappings of its elements (SPEC §3.2, §3.5): the targets
    /// the component maps each to and its fallback elsewhere. An element
    /// without one is mapped to the manifest's targets and falls back to
    /// the generic template export.
    pub mappings: EcoVec<MappingDecl>,
    /// The component's dynamic elements (SPEC §3.2, §10.5): the elements
    /// with runtime behaviour, and which of them are inputs (§10.6).
    pub runtime: EcoVec<RuntimeDecl>,
    /// The elements that are scopes of inputs (SPEC §10.6), such as
    /// `#inputs`: the inputs inside an instance are named within it.
    pub input_scopes: EcoVec<Name>,
    /// The component's asset importers (SPEC §3.2): the data formats it
    /// reads, which scripts name in `read(path, format: ..)`.
    pub importers: EcoVec<crate::ImporterDecl>,
    /// Its reference text (SPEC §3.2, D-1586-1): elements whose text
    /// [`Component::references`] sets from all of a build's instances.
    pub references: EcoVec<ReferenceDecl>,
    /// The named states of its elements (SPEC §3.2), which stylesheets
    /// address as paint-only pseudo-classes (`countdown:warning`).
    pub states: EcoVec<StateDecl>,
    /// The elements whose instances start a slide in a deck build (SPEC
    /// §3.2, §11.3, D-1314-1), such as the exam component's `question`.
    pub slides: EcoVec<SlideDecl>,
    /// The editor affordances of its elements (SPEC §3.2, §12.4): how an
    /// editor's inspector shows their fields, the handles that drag them
    /// and the grids drags snap to.
    pub affordances: EcoVec<crate::AffordanceDecl>,
    /// The entries it adds to an editor's insert menu (SPEC §3.2, §12.4):
    /// ready-made calls of its elements.
    pub insert_entries: EcoVec<crate::InsertEntry>,
    /// The units it adds to the unit registry (SPEC §3.2, §8.1).
    pub units: EcoVec<crate::UnitDecl>,
    /// The prefixes it adds to the unit registry.
    pub prefixes: EcoVec<crate::PrefixDecl>,
    /// The named constants it adds to the unit registry, which
    /// `constant(name)` shows.
    pub constants: EcoVec<crate::ConstantDecl>,
    /// The maths functions it declares (SPEC §3.2, §8.4), which formulas
    /// call.
    pub math_functions: EcoVec<crate::MathFunctionDecl>,
    /// The project templates it offers (SPEC §3.2, §12.1), which `folio
    /// new` and an editor's New Project dialog list beside the core's.
    pub project_templates: EcoVec<crate::ProjectTemplateDecl>,
    /// What it adds to an editor's window (SPEC §3.2, §12.4): status
    /// items, summary panels, commands and variant roles, as plain data.
    pub studio: crate::StudioContributions,
}

impl Declarations {
    /// Declarations that add nothing; a component sets the fields it needs.
    pub fn new() -> Self {
        Self::default()
    }
}
