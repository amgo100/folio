//! The style stage (SPEC §2.1, §5): matching stylesheet rules and
//! computing a style for every node of the document tree.
//!
//! - **Properties** ([`Properties`]): the built-in properties of SPEC §5.2
//!   and those of the components in use, each with a type, an initial
//!   value, inheritance, and whether it affects layout or only paint
//!   (SPEC §10.2), sorted into property groups.
//! - **Rules** ([`cascade()`]): a build reads the core's base stylesheet
//!   ([`BASE_STYLESHEET`]), its project stylesheets and what they
//!   `@import`, its variant's overlay stylesheets, and the overrides
//!   sheet. Tokens (`$accent`) are defined across them, and
//!   values are evaluated with the operators and standard library of
//!   scripts. `@variant` and `@target` blocks apply to the builds they
//!   name. Rules with `:step(..)` are collected for step styling, not
//!   applied.
//! - **Cascade**: origin first (defaults < base stylesheet < imported
//!   theme < project < variant overlay < target overlay < overrides sheet
//!   < local overrides in content), then specificity, then source order. There is no
//!   `!important`.
//! - **Matching** ([`styles()`]): a node is matched by a query keyed by
//!   what rules can see of it, so an insertion re-matches only the
//!   siblings whose position or neighbours a rule tests.
//! - **Render templates** ([`Expansion`]): `render` blocks, and those of
//!   the components in use, are compiled with the cascade; each element
//!   whose computed `template` chooses one carries its expansion, the
//!   pieces the text stage collects in place of its content (SPEC §5.3).
//! - **Computed styles** ([`ComputedStyle`]): text properties inherit, box
//!   properties do not; `em` lengths become absolute; values are stored as
//!   shared property groups with cheap hashes.
//!
//! This is the stage that becomes `folio-style` (SPEC §2.2) once its
//! interface settles.

mod base;
mod builtin;
mod computed;
mod explain;
mod export;
mod grid;
mod languages;
mod overrides;
mod page_backdrop;
mod props;
mod rules;
mod selector;
mod slide_footer;
mod state;
pub(crate) mod static_state;
mod template;
mod tree;
mod value;

pub(crate) use self::base::{Precompiled, precompiled};

/// What the code [`rust_of_component_sheets`] writes is built with: the
/// crate that registers components compiles their default sheets ahead of
/// time with it and hands them to the core with [`register_precompiled`]
/// (#438, #1558).
#[doc(hidden)]
pub mod precompiled {
    pub use super::base::{
        Builder, Precompiled, attr, call, compound, el, float, fr, kw, len, len_rem, list, part,
        qel, ratio, rgba, sel, str, val,
    };
    pub use super::selector::{AttrOp, Combinator, Pseudo};
    pub use super::value::Declared;
    pub use crate::eval;
}
pub use self::base::{
    base_items, is_precompiled, register_precompiled, rust_of_component_sheets, rust_of_rules,
};
pub(crate) use self::builtin::{builtin, builtin_id, id_of as builtin_id_of};
pub use self::computed::{Computed, ComputedStyle, PropertyGroup, StyleInterner};
pub use self::explain::{Declaration, Explained, Explanation, PropertySource, explain};
pub use self::export::{COLOR_SLOTS, ExportTheme, FONT_SLOTS};
pub(crate) use self::grid::shown_headers;
pub use self::grid::{Grow, Place, Track, headers, parse_tracks, place};
pub use self::languages::{Languages, TextPlace, languages};
pub use self::overrides::{OVERRIDE_LITERAL, Override, OverrideForm, STYLED, local_overrides};
pub(crate) use self::overrides::{is_style_field, is_styled};
pub(crate) use self::page_backdrop::{BackdropPage, unknown_function};
pub use self::page_backdrop::{PageBackdrop, PageBackdropDrawn, Turn};
pub use self::props::{ColumnProps, GroupId, PropId, Properties, Property};
pub(crate) use self::rules::slide_fields_read;
pub use self::rules::{
    AskedStates, BASE_STYLESHEET, Block, Cascade, Decl, DeclValue, Origin, Priority, Rule,
    SheetRules, StateRule, StepRule, Steps, base_from_source, cascade,
    component_sheets_from_source,
};
pub use self::selector::{
    Asked, Attr, AttrOp, AttrTest, CellPlace, Combinator, Compound, NameNeeds, Need, Needs,
    NodeName, NodeView, Position, Pseudo, Role, Selector, Specificity, Spot, Subject, Ways,
};
pub(crate) use self::slide_footer::{
    Piece as FooterPiece, SlideFooter, footer_box, split as split_footer,
};
pub(crate) use self::state::find_nodes;
pub use self::state::{
    ActiveRules, Condition, Repainted, StateElement, StateGroup, StateMatch, StateStyle,
    StateStyles, invisible, is_invisible, repaint, state_style, state_styles,
};
pub use self::static_state::shown_styles;
pub(crate) use self::template::is_shown;
pub use self::template::{
    Arranged, BACKDROP_PART, Backdrop, BackdropDrawn, Block as TemplateBlock, BlockKind,
    BoxGeometry, BoxLen, BoxPoint, Drawing as TemplateDrawing, Drawn, Expansion, HEADER_PART,
    LabelSource, LabelText, NodeSpace, OfficeClass, Piece, Placement, TRAILER_PART, Template,
    UNREAD_LABEL, Withheld, placements, spaces_in,
};
pub use self::tree::{
    AnimationStates, FurnitureDrawing, FurnitureParts, GeneratedDrawing, MARKER_PART,
    MINOR_TICK_PART, MasterStyle, NOTE_PART, PLACEHOLDER_PART, PieceStyle, Styled, StyledNode,
    TICK_PART, VECTOR_PART, cell_places, font_declaration, font_declarations, generated_drawings,
    pre_pass, slide_masters, styles,
};
pub(crate) use self::tree::{
    Child, Restyler, StepDecl, cell_spec, column_count, content_elements, holding, plain_view,
    styled_children, styled_with_steps,
};
pub(crate) use self::tree::{ScopedMaster, master_view, scoped_masters};
pub use self::value::{Declared, Sizes, TokenScope, coerce, compute, compute_sized};
pub(crate) use self::value::{number, scale};
