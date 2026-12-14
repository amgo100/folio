//! Editability classes (SPEC §12.4, "Editable model"; #142): whether what
//! a page shows can be edited where it is shown.
//!
//! Every rendered node is one of three classes, which [`Classifier`] reads
//! from the span maps of the pages ([`span_map`]) and from where the node
//! is written:
//!
//! - *literal*: written directly in a source file, outside any loop or
//!   function body, so it is edited in place;
//! - an *instance*: made by a call. Either the node is the call of an
//!   element or a function, whose fields are edited on the page, or it is
//!   written in a function's body and shown where the function is called,
//!   so that its definition opens in the source pane;
//! - *generated*: made by a loop, shown from an imported file, or the value
//!   of an expression, such as a variable or a field read from a data
//!   file. It is read-only on the page, and *Edit source* jumps to the
//!   loop, the definition in the imported file, or the expression.
//!
//! A node's class comes from the syntax around it: evaluation gives what a
//! loop iteration or a call makes the span of where it is written, and a
//! value shown in markup the span of the expression that shows it. A loop
//! decides before a function body, so text written in a loop in a function
//! is generated. A file is *imported* when some source of the world
//! imports it, and neither includes it nor is the entry file: content
//! defined there is shown in other files by name.
//!
//! [`Editable::edit_text`] answers whether an edit of the text may go to
//! the source: a literal answers with the bytes to edit, the others are
//! refused with where *Edit source* jumps.
//!
//! ```
//! use folio::editable::{Class, Classifier};
//! use folio::{Target, World, span_map};
//!
//! let mut world = World::new(
//!     "[project]\nentry = \"main.fol\"\nedition = \"2027\"\ncompiler = \"0.0.0\"\n",
//! )
//! .unwrap();
//! world
//!     .set_source("main.fol", "Kept. #for x in (1, 2) [Made ]\n")
//!     .unwrap();
//! let pages = folio::pages(&world, Target::Pdf, None).unwrap().unwrap();
//! let classifier = Classifier::new(&world);
//!
//! let glyphs = span_map::glyphs(&pages.pages[0].fragment);
//! let kept = glyphs.iter().find(|g| g.text() == "K").unwrap();
//! assert_eq!(classifier.glyph(kept.glyph).unwrap().class, Class::Literal);
//! let made = glyphs.iter().find(|g| g.text() == "M").unwrap();
//! let made = classifier.glyph(made.glyph).unwrap();
//! assert_eq!(made.class, Class::Generated);
//! // An edit is refused, with the loop to jump to.
//! let refused = made.edit_text().unwrap_err();
//! assert_eq!(refused.jump.bytes, 7..30);
//! ```
//!
//! [`span_map`]: crate::span_map

use std::collections::HashSet;
use std::ops::Range;

use ecow::EcoString;
use folio_component::{Fragment, Glyph, ObjectBox, SourceRef};
use folio_syntax::{FileId, LinkedNode, SyntaxKind, ast};

use crate::World;
use crate::diag::Files;
use crate::span_map::{span, text_range};

/// The editability class of a rendered node (SPEC §12.4).
#[derive(Debug, Copy, Clone, Eq, PartialEq, Hash)]
pub enum Class {
    /// Written directly in a source file: edited in place.
    Literal,
    /// Made by a call: its fields are edited on the page, and its
    /// definition opens in the source pane.
    Instance,
    /// Made by a loop, an import or a data file: read-only on the page.
    Generated,
}

/// A part of a source file.
#[derive(Debug, Clone, Eq, PartialEq, Hash)]
pub struct Place {
    /// The file.
    pub file: FileId,
    /// Its path in the project.
    pub path: EcoString,
    /// The bytes of its text.
    pub bytes: Range<usize>,
}

/// What a rendered node is, from [`Classifier`].
#[derive(Debug, Clone, Eq, PartialEq, Hash)]
pub struct Editable {
    /// Its class.
    pub class: Class,
    /// Where it is written: for a glyph of text written as it is, the bytes
    /// of the characters it shows; else the whole node.
    pub node: Place,
    /// For an instance, the call the node is: the element or function call
    /// whose fields the page edits. `None` for text written in a function's
    /// body, which does not know the call that shows it.
    pub call: Option<Place>,
    /// For an instance written in a function's body, the definition: the
    /// `let` binding of the function, or the function itself.
    pub definition: Option<Place>,
    /// Where *Edit source* jumps: the node for a literal, the definition or
    /// the call for an instance, and for generated content the innermost
    /// loop around it, its definition in the imported file, or the
    /// expression whose value it is.
    pub jump: Place,
}

/// An edit refused because the node is not literal, from
/// [`Editable::edit_text`].
#[derive(Debug, Clone, Eq, PartialEq, Hash)]
pub struct Refused {
    /// The node's class.
    pub class: Class,
    /// Where *Edit source* jumps instead.
    pub jump: Place,
}

impl Editable {
    /// Whether text typed on the page may change the node's source: the
    /// bytes to edit for a literal, refused with a jump target otherwise.
    /// An instance's fields are edited with `set_field`, not here.
    pub fn edit_text(&self) -> Result<&Place, Refused> {
        match self.class {
            Class::Literal => Ok(&self.node),
            class => Err(Refused {
                class,
                jump: self.jump.clone(),
            }),
        }
    }
}

/// Classifies the nodes that pages show, against the sources of one
/// revision of a world.
#[derive(Debug)]
pub struct Classifier<'a> {
    files: &'a World,
    /// The files that are imported and not included.
    imported: HashSet<FileId>,
}

impl<'a> Classifier<'a> {
    /// A classifier for the sources of `world` as they are now.
    pub fn new(world: &'a World) -> Self {
        let mut imports = HashSet::new();
        let mut includes = HashSet::new();
        includes.insert(world.manifest().project.entry.v.as_str().to_owned());
        for path in world.source_paths() {
            let Some(source) = world.source(path.as_str()) else {
                continue;
            };
            collect_modules(
                &LinkedNode::new(source.root()),
                path,
                &mut imports,
                &mut includes,
            );
        }
        let imported = imports
            .difference(&includes)
            .filter_map(|path| world.id(path))
            .collect();
        Self {
            files: world,
            imported,
        }
    }

    /// The class of what a glyph shows.
    pub fn glyph(&self, glyph: &Glyph) -> Option<Editable> {
        let (node, within) = &glyph.source;
        let within = within.start as usize..within.end as usize;
        self.classify(*node, Some(within))
    }

    /// The class of the node a fragment is drawn for.
    pub fn fragment(&self, fragment: &Fragment) -> Option<Editable> {
        self.classify(fragment.source, None)
    }

    /// The class of the element an object is the box of.
    pub fn object(&self, object: &ObjectBox) -> Option<Editable> {
        self.classify(object.location.source, None)
    }

    /// The class of a source node, as a glyph, shape or fragment names it,
    /// or `None` when it is detached or not of a source in its current
    /// revision.
    pub fn node(&self, node: SourceRef) -> Option<Editable> {
        self.classify(node, None)
    }

    fn classify(&self, node: SourceRef, within: Option<Range<usize>>) -> Option<Editable> {
        let span = span(node);
        let id = span.id()?;
        let source = Files::source(self.files, id)?;
        let path = Files::path(self.files, id)?;
        let found = source.find(span)?;
        let place = |bytes: Range<usize>| Place {
            file: id,
            path: path.clone(),
            bytes,
        };
        let bytes = match within {
            Some(within) => text_range(&source, span, within)?,
            None => found.range(),
        };
        let node = place(bytes);

        let mut innermost_loop = None;
        let mut function = None;
        let mut top_binding = None;
        let mut at = Some(&found);
        while let Some(here) = at {
            match here.kind() {
                SyntaxKind::ForLoop | SyntaxKind::WhileLoop => {
                    innermost_loop.get_or_insert(here.range());
                }
                SyntaxKind::Closure if function.is_none() => {
                    let definition = here
                        .parent()
                        .filter(|parent| parent.kind() == SyntaxKind::LetBinding)
                        .map_or(here.range(), |parent| parent.range());
                    function = Some(definition);
                }
                SyntaxKind::LetBinding => top_binding = Some(here.range()),
                _ => {}
            }
            at = here.parent();
        }

        let made = |class, jump: Range<usize>| Editable {
            class,
            node: node.clone(),
            call: None,
            definition: None,
            jump: place(jump),
        };
        if let Some(range) = innermost_loop {
            return Some(made(Class::Generated, range));
        }
        if let Some(range) = function {
            return Some(Editable {
                definition: Some(place(range.clone())),
                ..made(Class::Instance, range)
            });
        }
        if self.imported.contains(&id) {
            let jump = top_binding.unwrap_or_else(|| node.bytes.clone());
            return Some(made(Class::Generated, jump));
        }
        if is_call(&found) {
            let range = found.range();
            return Some(Editable {
                call: Some(place(range.clone())),
                ..made(Class::Instance, range)
            });
        }
        if is_value(&found) {
            return Some(made(Class::Generated, found.range()));
        }
        let jump = node.bytes.clone();
        Some(made(Class::Literal, jump))
    }
}

/// Whether a node is the call of an element or a function.
fn is_call(node: &LinkedNode<'_>) -> bool {
    matches!(node.kind(), SyntaxKind::FuncCall | SyntaxKind::MathCall)
}

/// Whether a node is an expression whose value is shown, rather than
/// markup or a literal written as it is shown: a variable, a field, an
/// operation. A string literal is written as it is shown, and markup and
/// math are their own text.
fn is_value(node: &LinkedNode<'_>) -> bool {
    matches!(
        node.kind(),
        SyntaxKind::Ident
            | SyntaxKind::FieldAccess
            | SyntaxKind::Binary
            | SyntaxKind::Unary
            | SyntaxKind::Conditional
            | SyntaxKind::CodeBlock
            | SyntaxKind::Parenthesized
            | SyntaxKind::Int
            | SyntaxKind::Float
            | SyntaxKind::Numeric
            | SyntaxKind::Bool
            | SyntaxKind::None
            | SyntaxKind::Auto
            | SyntaxKind::Array
            | SyntaxKind::Dict
    )
}

/// Collects the paths that a file's imports and includes name, resolved
/// from the file's own path.
fn collect_modules(
    node: &LinkedNode<'_>,
    path: &folio_core::project::ProjectPath,
    imports: &mut HashSet<String>,
    includes: &mut HashSet<String>,
) {
    let named = match node.kind() {
        SyntaxKind::ModuleImport => node
            .cast::<ast::ModuleImport<'_>>()
            .map(|import| (import.source(), &mut *imports)),
        SyntaxKind::ModuleInclude => node
            .cast::<ast::ModuleInclude<'_>>()
            .map(|include| (include.source(), &mut *includes)),
        _ => None,
    };
    if let Some((ast::Expr::Str(text), set)) = named
        && let Some(target) = path.join(text.get().as_str())
    {
        set.insert(target.as_str().to_owned());
    }
    for child in node.children() {
        collect_modules(&child, path, imports, includes);
    }
}
