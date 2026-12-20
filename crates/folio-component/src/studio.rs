//! Studio contributions (SPEC §3.2, §12.4, #1563): what a component adds
//! to an editor's window, as plain data that the editor renders the same
//! way for every component.
//!
//! - [`StatusItemDecl`]: an aggregate shown in the status bar, such as the
//!   exam's total marks.
//! - [`SummaryPanelDecl`]: a panel that tables the instances of some of the
//!   component's elements, each row leading to its instance, such as the
//!   exam's outline of questions and parts.
//! - [`CommandDecl`]: an entry of the command palette that inserts one of
//!   the component's insert-menu entries, or sets a field of the element
//!   at the caret.
//! - [`VariantRoleDecl`]: a word and a colour for a variant name the
//!   component's stylesheet gives a meaning, such as `markscheme` as
//!   *Mark scheme*.
//!
//! Every word is a locale string the component declares. None of it runs
//! code: an editor reads it, and the core computes what it shows (an
//! aggregate's value, the instances a panel lists) as it computes the
//! rest of a build.

use ecow::{EcoString, EcoVec};

use crate::Name;

/// What a component adds to an editor's window (SPEC §3.2, §12.4).
///
/// It is `#[non_exhaustive]`: build one with [`StudioContributions::new`]
/// and set the fields it needs.
#[derive(Debug, Clone, Default, Eq, PartialEq, Hash)]
#[non_exhaustive]
pub struct StudioContributions {
    /// Items of the status bar.
    pub status_items: EcoVec<StatusItemDecl>,
    /// Summary panels.
    pub summary_panels: EcoVec<SummaryPanelDecl>,
    /// Entries of the command palette.
    pub commands: EcoVec<CommandDecl>,
    /// Words and colours of variant names.
    pub variant_roles: EcoVec<VariantRoleDecl>,
}

impl StudioContributions {
    /// Contributions that add nothing.
    pub fn new() -> Self {
        Self::default()
    }

    /// Whether they add nothing.
    pub fn is_empty(&self) -> bool {
        self.status_items.is_empty()
            && self.summary_panels.is_empty()
            && self.commands.is_empty()
            && self.variant_roles.is_empty()
    }
}

/// An item of the status bar: the value of one of the component's
/// aggregates in the build shown, after a word (`Marks: 47`).
///
/// It is `#[non_exhaustive]`: build one with [`StatusItemDecl::new`].
#[derive(Debug, Clone, Eq, PartialEq, Hash)]
#[non_exhaustive]
pub struct StatusItemDecl {
    /// Its name, unique among the component's status items.
    pub name: Name,
    /// The key of the locale string it shows before the value.
    pub label: Name,
    /// The aggregate whose value it shows, one of the component's.
    pub aggregate: Name,
}

impl StatusItemDecl {
    /// An item that shows an aggregate after a locale string.
    pub fn new(name: Name, label: Name, aggregate: Name) -> Self {
        Self {
            name,
            label,
            aggregate,
        }
    }
}

/// A summary panel: a table of the instances of some of the component's
/// elements that the build shows, in document order, one row each, an
/// instance inside another listed one a level deeper, each row leading to
/// where its instance is written.
///
/// It is `#[non_exhaustive]`: build one with [`SummaryPanelDecl::new`].
#[derive(Debug, Clone, Eq, PartialEq, Hash)]
#[non_exhaustive]
pub struct SummaryPanelDecl {
    /// Its name, unique among the component's panels.
    pub name: Name,
    /// The key of the locale string that titles it.
    pub title: Name,
    /// The elements whose instances it lists, the component's.
    pub elements: EcoVec<Name>,
    /// Its columns, in order.
    pub columns: EcoVec<SummaryColumn>,
}

impl SummaryPanelDecl {
    /// A panel of the instances of `elements`, with no columns yet.
    pub fn new(name: Name, title: Name, elements: impl IntoIterator<Item = Name>) -> Self {
        Self {
            name,
            title,
            elements: elements.into_iter().collect(),
            columns: EcoVec::new(),
        }
    }

    /// The panel, with one more column.
    pub fn column(mut self, column: SummaryColumn) -> Self {
        self.columns.push(column);
        self
    }
}

/// A column of a summary panel.
///
/// It is `#[non_exhaustive]`: build one with [`SummaryColumn::new`].
#[derive(Debug, Clone, Eq, PartialEq, Hash)]
#[non_exhaustive]
pub struct SummaryColumn {
    /// The key of the locale string that heads it.
    pub label: Name,
    /// What each row shows in it.
    pub value: ColumnValue,
}

impl SummaryColumn {
    /// A column headed by a locale string.
    pub fn new(label: Name, value: ColumnValue) -> Self {
        Self { label, value }
    }
}

/// What a row of a summary panel shows in a column.
#[derive(Debug, Clone, Eq, PartialEq, Hash)]
#[non_exhaustive]
pub enum ColumnValue {
    /// The number the instance shows (`1`, `(a)`), as Resolve numbered it.
    Number,
    /// The first of some fields that the instance has and that is not
    /// `none`, as plain text: its own fields and those the component
    /// computes for it (a question's computed `total`, else a part's
    /// `marks`); empty where it has none of them.
    Field(EcoVec<Name>),
    /// The start of the plain text of the instance's body.
    Text,
}

/// An entry of the command palette.
///
/// It is `#[non_exhaustive]`: build one with [`CommandDecl::new`].
#[derive(Debug, Clone, Eq, PartialEq, Hash)]
#[non_exhaustive]
pub struct CommandDecl {
    /// Its name, unique among the component's commands.
    pub name: Name,
    /// The key of the locale string the palette shows it as.
    pub label: Name,
    /// What it does.
    pub action: CommandAction,
}

impl CommandDecl {
    /// A command shown as a locale string.
    pub fn new(name: Name, label: Name, action: CommandAction) -> Self {
        Self {
            name,
            label,
            action,
        }
    }
}

/// What a command does.
#[derive(Debug, Clone, Eq, PartialEq, Hash)]
#[non_exhaustive]
pub enum CommandAction {
    /// Inserts one of the component's insert-menu entries at the caret,
    /// as the insert menu does.
    Insert(Name),
    /// Sets a field of the innermost instance of one of the component's
    /// elements around the caret to a value, written as script source
    /// (`3`, `"top"`).
    SetField {
        /// The element.
        element: Name,
        /// The field, one of the element's.
        field: Name,
        /// The value, as script source.
        value: EcoString,
    },
}

/// A variant name the component's stylesheet gives a meaning, with the
/// word and colour an editor shows it in, wherever a project declares a
/// variant of that name.
///
/// It is `#[non_exhaustive]`: build one with [`VariantRoleDecl::new`].
#[derive(Debug, Clone, Eq, PartialEq, Hash)]
#[non_exhaustive]
pub struct VariantRoleDecl {
    /// The variant name (`markscheme`).
    pub variant: Name,
    /// The key of the locale string it is shown as (*Mark scheme*).
    pub label: Name,
    /// Its colour, as red, green and blue.
    pub colour: [u8; 3],
}

impl VariantRoleDecl {
    /// A role for a variant name.
    pub fn new(variant: Name, label: Name, colour: [u8; 3]) -> Self {
        Self {
            variant,
            label,
            colour,
        }
    }

    /// Its colour as CSS writes it: `#b4540a`.
    pub fn hex(&self) -> EcoString {
        let [r, g, b] = self.colour;
        ecow::eco_format!("#{r:02x}{g:02x}{b:02x}")
    }
}
