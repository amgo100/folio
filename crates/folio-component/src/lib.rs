//! The component interface of Folio (SPEC §3): the [`Component`] trait, the
//! component [`Registry`] and manifests, the declarations of the element,
//! property and template extension points, and the interface types shared
//! with layout and rendering (glyph runs, graphic primitives, [`Fragment`],
//! [`Abs`] and other units).
//!
//! Components reach the compiler only through this crate, so it depends on no
//! other part of the core; `tests/it/dependency_direction.rs` enforces that. The
//! interface is defined in WebAssembly-compatible terms (SPEC §3.4): plain data
//! in and out, with no references into core internals, so a WebAssembly tier
//! can later serve the same interface.
//!
//! # Extension points
//!
//! This version of the interface has these extension points of SPEC §3.2:
//!
//! - **Elements**: [`ElementSchema`]s with fields, kind, body slots and a
//!   counter, and the [`LocaleString`]s their generated words use.
//! - **Properties**: [`PropertyDecl`]s with a type, an initial value,
//!   inheritance, and whether they affect layout or only paint.
//! - **Templates**: default and named render templates ([`TemplateDecl`]),
//!   written in the stylesheet language.
//! - **Default stylesheet**: [`Declarations::stylesheet`], the default look of
//!   the component's elements, below every stylesheet of a project.
//! - **Lints**: [`Component::lint`], checks over an [`InstanceTree`] of the
//!   component's element instances that return [`LintDiagnostic`]s, reading
//!   the fields [`LintReads`] names.
//! - **Aggregates**: [`AggregateDecl`]s, query functions over the
//!   component's element instances that [`Component::aggregate`] computes
//!   from an [`InstanceTree`], such as an exam's total marks.
//! - **Reference text**: [`ReferenceDecl`]s, elements whose text
//!   [`Component::references`] sets from all of a build's instances of them
//!   at once, with the data files they name, such as citations and the
//!   bibliography that lists what they cite.
//! - **Graphic generators**: [`GeneratorDecl`]s, elements whose instances
//!   [`Component::generate`] draws in the Style stage as graphic
//!   [`Primitive`]s, reading the computed values of the properties it
//!   declares, sampling functions and measuring text through a
//!   [`GraphicCx`].
//! - **Runtime behaviour**: [`RuntimeDecl`]s, dynamic elements whose
//!   [`RuntimeBehaviour`] declares a [`RuntimeSignature`] (states and
//!   published values, which `bind:` and triggers are checked against) and
//!   a [`StaticFallback`] for static targets, and whose live half (a
//!   [`StateBlob`] changed by [`Event`]s, ticks and a [`View`]) the live
//!   runtime drives; inputs among them, and the elements that scope inputs.
//! - **States**: [`StateDecl`]s, the named states of an element, which
//!   stylesheets address as pseudo-classes (`slider:dragging`); rules on
//!   them may set paint properties and `state-effect` only.
//! - **Maths functions**: [`MathFunctionDecl`]s, functions a formula
//!   calls, whose [`Component::math`] answers ordinary [`MathNode`]s of the
//!   core's maths tree with [`SpeechPiece`]s that say them, so that
//!   layout, the Office writers, alt text and the maths editor need nothing
//!   of the component's own (SPEC §3.2, §8.4).
//! - **Target mappings**: the targets a component maps its elements to
//!   ([`ComponentManifest::targets`], [`MappingDecl`]) and the fallback each
//!   element declares for the others; [`resolve_mapping`] works out the
//!   fallback chain of SPEC §3.5 (the component's mapping, the generic
//!   mapping, a placeholder), so a missing mapping never fails a build.
//!
//! Layout containers (SPEC §3.3) are not part of this version: the regions
//! a container fills are published once the page builder defines them
//! (D-587-1).
//!
//! A component's elements and properties live in its namespace
//! ([`ComponentName::namespace`]), so they can always be written qualified
//! (`exam.question`); how unqualified names resolve is decided by the core
//! from the project's lockfile (SPEC §3.6).

#![forbid(unsafe_code)]

mod affordance;
mod aggregate;
mod component;
pub mod conformance;
mod container;
mod decimal;
mod draw;
mod element;
mod export;
mod fragment;
mod furniture;
mod geom;
mod graphic;
mod image;
mod importer;
mod instance;
mod lint;
mod mapping;
mod math;
mod names;
mod project_template;
mod property;
mod reference;
mod registry;
mod roman;
mod runtime;
mod slide;
mod state;
mod studio;
mod suggest;
mod template;
mod text;
mod units;
mod value;

pub use self::affordance::{
    AffordanceDecl, Edge, FieldAffordance, HandleDecl, InsertCall, InsertEntry, InsertPiece,
    SnapGrid, Steps, Widget,
};
pub use self::aggregate::{AggregateDecl, ComputedFieldDecl, LintReads};
pub use self::component::{
    Component, ComponentIssue, ComponentManifest, ComponentsCx, Declarations, Formatting,
    INTERFACE_VERSION, SUPPORTED_INTERFACES,
};
pub use self::container::{
    BlockPeek, ChildFlow, ContainerDecl, ContainerResult, ContainerState, FloatArea, FloatEdge,
    FlowPiece, FlowPosition, FlowStretch, IntrinsicSizes, LayoutContainer, LayoutCx, OfficeColumns,
    Regions,
};
pub use self::decimal::{Decimal, MAX_DIGITS, MAX_EXPONENT, MINUS, Measured, signed_integer};
pub use self::draw::{
    Color, Dash, FillRule, LineCap, LineJoin, Paint, Path, PathItem, Shape, Stroke,
};
pub use self::element::{
    BODY, Body, ContentKind, CounterDecl, ElementKind, ElementSchema, FieldDecl, LAYOUT_HINTS,
    LocaleString, SlotDecl, UNIVERSAL_FIELDS, Within,
};
pub use self::export::{ExportBlock, ExportInline};
pub use self::fragment::{Fragment, FragmentItem, ImageBox, ObjectBox, PictureLine};
pub use self::furniture::{
    DRAWING_FURNITURE, FIELD_FURNITURE, FurnitureDecl, GRAPHIC_FURNITURE, Mark,
    PAGE_COUNT_FURNITURE, PageView, RESERVED_FURNITURE, SECTION_FURNITURE, WORD_FURNITURE,
    is_reserved_furniture,
};
pub use self::geom::{Abs, Em, Point, Ratio, Rect, Scalar, Size};
pub use self::graphic::{
    AxisTitle, AxisTitleForm, GeneratorDecl, Geometry, Graphic, GraphicCx, GraphicItem,
    GraphicPoint, GraphicProblem, GridLevel, LabelPiece, LabelSide, LabelText, Primitive,
};
pub use self::image::{Image, ImageFormat, Orientation};
pub use self::importer::{ImportError, ImporterDecl, RESERVED_FORMATS};
pub use self::instance::{Instance, InstanceTree, Part};
pub use self::lint::{LintDiagnostic, Related, Severity};
pub use self::mapping::{
    ExportClass, Fallback, MAPPED_TARGETS, Mapping, MappingDecl, MappingFacts, resolve_mapping,
};
pub use self::math::{
    MAX_MATH_DEPTH, MAX_MATH_FORMS, MAX_MATH_NODES, MathAlphabet, MathArg, MathArgs, MathError,
    MathForm, MathFunctionDecl, MathNode, MathOutput, MathParamDecl, MathParamKind, MathSpace,
    SpeechPiece, SymbolClass, TextPiece, check_output as check_math_output, is_number_literal,
};
pub use self::names::{ComponentName, Name, QualifiedName, Target, is_ident};
pub use self::project_template::{
    COMPILER_PLACEHOLDER, ProjectTemplateDecl, RESERVED_TEMPLATES, TEMPLATE_MANIFEST,
};
pub use self::property::{Effect, PropertyDecl};
pub use self::reference::{
    DataFile, FilePlace, ReferenceDecl, ReferenceInput, ReferenceInstance, ReferenceSet,
};
pub use self::registry::{Registered, Registry, RegistryError};
pub use self::roman::{MAX_ROMAN, roman};
pub use self::runtime::{
    Control, Embed, Event, FallbackPiece, FallbackWord, Key, PointerKind, PublishedValue, Role,
    RuntimeBehaviour, RuntimeDecl, RuntimeSignature, SessionTime, StateBlob, StaticFallback,
    Trigger, ValueKind, View, published_value,
};
pub use self::slide::SlideDecl;
pub use self::state::{RESERVED_STATES, StateDecl};
pub use self::studio::{
    ColumnValue, CommandAction, CommandDecl, StatusItemDecl, StudioContributions, SummaryColumn,
    SummaryPanelDecl, VariantRoleDecl,
};
pub use self::suggest::{edit_distance, suggest};
pub use self::template::TemplateDecl;
pub use self::text::{FontId, Glyph, GlyphRun, Location, SourceRef};
pub use self::units::{ConstantDecl, PhraseDecl, PrefixDecl, UnitDecl, UnitWordsDecl};
pub use self::value::{FieldType, PropertyType, Value};
