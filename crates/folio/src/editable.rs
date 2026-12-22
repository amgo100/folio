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
//! - *generated*: made by a loop or a list with a body
//!   (`#list-of(question)[..]`), shown from an imported file, or the value
//!   of an expression, such as a variable or a field read from a data
//!   file. It is read-only on the page, and *Edit source* jumps to the
//!   loop (or the row of the data file the iteration showed), the
//!   definition in the imported file, or the expression.
//!
//! A node's class comes from the syntax around it: evaluation gives what a
//! loop iteration or a call makes the span of where it is written, and a
//! value shown in markup the span of the expression that shows it. A loop
//! decides before a function body, so text written in a loop in a function
//! is generated. A file is *imported* when a source the build reads
//! imports it, and no such source includes it, nor is it the entry file:
//! content defined there is shown in other files by name.
//!
//! Where the page names the instance a node is shown in
//! ([`Classifier::placed`], [`Classifier::fragment`],
//! [`Classifier::object`]), the instance's origin, the loop iterations and
//! calls that made it (SPEC §2.3), tells more:
//!
//! - For content made in a loop, which iteration made it. Where the loop
//!   iterates over the rows of a data file (`csv(..)`, `json(..)`, a
//!   variable bound to one, a field of one, or the item of an outer loop
//!   over one), *Edit source* jumps to that row of the file. Origins are
//!   hashes, so the classifier builds the origin of each iteration of the
//!   loops around the node and compares: it finds the iteration of loops
//!   written outside any function, for content shown inside an element the
//!   iteration made, such as a table cell or a list item. Text that a loop
//!   puts straight into a paragraph shares the paragraph's instance with
//!   the other iterations', so it jumps to the loop.
//! - For content written in a function's body, the call that shows it: the
//!   call written at the top level of a file whose origin the instance
//!   has, or else the one call of the function written by its name in the
//!   sources the build reads, where there is only one.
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
//! let classifier = Classifier::new(&world, None).unwrap();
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

use std::collections::{HashMap, HashSet};
use std::ops::Range;

use ecow::EcoString;
use folio_component::{Fragment, Glyph, ImageBox, Location, Name, ObjectBox, SourceRef};
use folio_core::eval::{Element, Node, Value};
use folio_core::locate::{Frame, Origin};
use folio_core::project::ProjectPath;
use folio_syntax::ast::AstNode;
use folio_syntax::{FileId, LinkedNode, Source, Span, SyntaxKind, ast};

use crate::diag::Files;
use crate::span_map::{Placed, span, text_range};
use crate::{BuildKey, Failed, FileKind, Target, World};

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
    /// whose fields the page edits. For content written in a function's
    /// body, the call that shows it, where the classifier can tell which
    /// (see the module's documentation), else `None`.
    pub call: Option<Place>,
    /// For an instance written in a function's body, the definition: the
    /// `let` binding of the function, or the function itself.
    pub definition: Option<Place>,
    /// Where *Edit source* jumps: the node for a literal, the definition or
    /// the call for an instance, and for generated content the innermost
    /// loop around it (the row of the data file it iterates over, where
    /// the classifier can tell which), its definition in the imported
    /// file, or the expression whose value it is.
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
/// revision of a world and the document of one of its variants.
#[derive(Debug)]
pub struct Classifier<'a> {
    files: &'a World,
    /// The content files the build reads.
    read: Vec<ProjectPath>,
    /// The files that are imported and not included.
    imported: HashSet<FileId>,
    /// For each element instance of the document tree, the instance
    /// evaluation made that holds it: the element itself, or for a
    /// paragraph, list or section that the document model made, the
    /// nearest element around it that evaluation made. Its origin as
    /// evaluation recorded it, and its span.
    made: HashMap<Location, (Origin, Span)>,
}

/// The most origins the classifier builds to find the iterations that
/// made an instance: enough for a loop of a hundred thousand rows, or
/// two nested loops of a thousand each.
const ITERATION_BUDGET: u64 = 1 << 20;

impl<'a> Classifier<'a> {
    /// A classifier for the sources of `world` as they are now, and the
    /// document of a variant, `None` for a project that declares none:
    /// the build of that variant decides which files are read, imported
    /// and included, and its document tree which instances loop iterations
    /// and calls made. Fails as [`crate::sources_read`] fails.
    pub fn new(world: &'a World, variant: Option<&Name>) -> Result<Self, Failed> {
        let build = BuildKey {
            variant: variant.cloned(),
            version: None,
            target: Target::Pdf,
        };
        let (files, _) = crate::sources_read(world, &build)?;
        let read: Vec<ProjectPath> = files
            .iter()
            .filter(|file| file.kind == FileKind::Content)
            .map(|file| file.path.clone())
            .collect();
        let mut imports = HashSet::new();
        let mut includes = HashSet::new();
        includes.insert(world.manifest().project.entry.v.as_str().to_owned());
        for path in &read {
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
        let mut made = HashMap::new();
        if let Some(document) = crate::document(world, variant)? {
            collect_made(&document.root, None, &mut made);
        }
        Ok(Self {
            files: world,
            read,
            imported,
            made,
        })
    }

    /// The class of what a glyph shows, without the instance it is shown
    /// in: [`Self::placed`] tells more where the glyph's run is at hand.
    pub fn glyph(&self, glyph: &Glyph) -> Option<Editable> {
        let (node, within) = &glyph.source;
        let within = within.start as usize..within.end as usize;
        self.classify(*node, Some(within), None)
    }

    /// The class of what a glyph on a page shows, read with the instance
    /// its run names for it.
    pub fn placed(&self, placed: &Placed<'_>) -> Option<Editable> {
        let (node, within) = &placed.glyph.source;
        let within = within.start as usize..within.end as usize;
        let index = placed
            .run
            .glyphs
            .iter()
            .position(|glyph| std::ptr::eq(glyph, placed.glyph))
            .and_then(|index| u32::try_from(index).ok());
        // The instance the run names for the glyph, else the box's.
        let named = index.and_then(|index| {
            placed
                .run
                .instances
                .iter()
                .take_while(|(first, _)| *first <= index)
                .last()
                .map(|(_, location)| *location)
        });
        let instance = named
            .filter(|location| *location != Location::DETACHED)
            .unwrap_or(Location {
                source: placed.fragment.source,
                instance: placed.fragment.instance,
            });
        let instance = Some(instance);
        self.classify(*node, Some(within), instance)
    }

    /// The class of the node a fragment is drawn for.
    pub fn fragment(&self, fragment: &Fragment) -> Option<Editable> {
        let location = Location {
            source: fragment.source,
            instance: fragment.instance,
        };
        self.classify(fragment.source, None, Some(location))
    }

    /// The class of the element an object is the box of.
    pub fn object(&self, object: &ObjectBox) -> Option<Editable> {
        self.classify(object.location.source, None, Some(object.location))
    }

    /// The class of the element an image is the picture of.
    pub fn image(&self, image: &ImageBox) -> Option<Editable> {
        self.classify(image.location.source, None, Some(image.location))
    }

    /// The class of a source node, as a glyph, shape or fragment names it,
    /// or `None` when it is detached or not of a source in its current
    /// revision.
    pub fn node(&self, node: SourceRef) -> Option<Editable> {
        self.classify(node, None, None)
    }

    fn classify(
        &self,
        node: SourceRef,
        within: Option<Range<usize>>,
        instance: Option<Location>,
    ) -> Option<Editable> {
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
        let made = instance.and_then(|location| self.made.get(&location).copied());

        // The loops around the node, innermost first, and whether a
        // function's body holds them.
        let mut loops = Vec::new();
        let mut list = None;
        let mut function = None;
        let mut in_function = false;
        let mut top_binding = None;
        let mut at = Some(found.clone());
        while let Some(here) = at {
            let here: LinkedNode<'_> = here;
            match here.kind() {
                SyntaxKind::ForLoop | SyntaxKind::WhileLoop => loops.push(here.clone()),
                SyntaxKind::Closure => {
                    in_function = true;
                    if function.is_none() {
                        let binding = here
                            .parent()
                            .filter(|parent| parent.kind() == SyntaxKind::LetBinding)
                            .cloned();
                        let bound = binding.is_some();
                        function = Some((binding.unwrap_or_else(|| here.clone()), bound));
                    }
                }
                SyntaxKind::LetBinding => top_binding = Some(here.range()),
                // The body of a list is set for each element it lists
                // (SPEC §4.5); the list's own call is no content of it.
                SyntaxKind::FuncCall
                    if list.is_none()
                        && here.range() != found.range()
                        && folio_edit::repeats(&here) =>
                {
                    list = Some(here.range());
                }
                _ => {}
            }
            at = here.parent().cloned();
        }

        let made_class = |class, jump: Place| Editable {
            class,
            node: node.clone(),
            call: None,
            definition: None,
            jump,
        };
        if let Some(innermost) = loops.first() {
            let row = (!in_function)
                .then(|| made.and_then(|made| self.data_row(&source, &path, &loops, made)))
                .flatten();
            let jump = row.unwrap_or_else(|| place(innermost.range()));
            return Some(made_class(Class::Generated, jump));
        }
        if let Some(list) = list {
            return Some(made_class(Class::Generated, place(list)));
        }
        if let Some((binding, bound)) = function {
            let definition = place(binding.range());
            let call = bound.then(|| self.call_site(&binding, made)).flatten();
            return Some(Editable {
                call,
                definition: Some(definition.clone()),
                ..made_class(Class::Instance, definition)
            });
        }
        if self.imported.contains(&id) {
            let jump = top_binding.unwrap_or_else(|| node.bytes.clone());
            return Some(made_class(Class::Generated, place(jump)));
        }
        if is_call(&found) {
            let call = place(found.range());
            return Some(Editable {
                call: Some(call.clone()),
                ..made_class(Class::Instance, call)
            });
        }
        if is_value(&found) {
            return Some(made_class(Class::Generated, place(found.range())));
        }
        let jump = node.clone();
        Some(made_class(Class::Literal, jump))
    }

    /// The row of a data file that the iteration which made an instance
    /// iterated over, for content written in `loops` (innermost first, all
    /// outside any function) and shown in the instance `made`.
    fn data_row(
        &self,
        source: &Source,
        path: &EcoString,
        loops: &[LinkedNode<'_>],
        (origin, made_span): (Origin, Span),
    ) -> Option<Place> {
        // The instance must be made in the innermost loop's body, so that
        // the iteration that made it is the one that shows the node.
        let innermost = loops.first()?;
        let made_at = source.find(made_span)?.range();
        let body = match innermost.kind() {
            SyntaxKind::ForLoop => innermost
                .cast::<ast::ForLoop<'_>>()?
                .body()
                .to_untyped()
                .clone(),
            _ => innermost
                .cast::<ast::WhileLoop<'_>>()?
                .body()
                .to_untyped()
                .clone(),
        };
        let body_at = source.find(body.span())?.range();
        if made_at.start < body_at.start || made_at.end > body_at.end {
            return None;
        }
        let outermost_first: Vec<&LinkedNode<'_>> = loops.iter().rev().collect();
        let indices = iterations(&outermost_first, origin)?;
        let file = ProjectPath::new(path.as_str())?;
        let row = row_of(source, &file, &outermost_first, &indices)?;
        let bytes = self.files.file(row.file.as_str())?;
        let range = row.locate(&bytes)?;
        Some(Place {
            file: self.files.id(row.file.as_str())?,
            path: row.file.as_str().into(),
            bytes: range,
        })
    }

    /// The call that shows content written in the body of the function
    /// `definition` binds: the one whose site the instance's origin names,
    /// else the only call written by the function's name.
    fn call_site(&self, binding: &LinkedNode<'_>, made: Option<(Origin, Span)>) -> Option<Place> {
        let ast::LetBindingKind::Closure(name) = binding.cast::<ast::LetBinding<'_>>()?.kind()
        else {
            return None;
        };
        let name = name.get().clone();
        let mut calls = Vec::new();
        for path in &self.read {
            let Some(source) = self.files.source(path.as_str()) else {
                continue;
            };
            let Some(id) = self.files.id(path.as_str()) else {
                continue;
            };
            collect_calls(&LinkedNode::new(source.root()), &name, &mut |call| {
                calls.push((
                    call.span(),
                    Place {
                        file: id,
                        path: path.as_str().into(),
                        bytes: call.range(),
                    },
                ));
            });
        }
        if let Some((origin, _)) = made {
            let anchored: Vec<&Place> = calls
                .iter()
                .filter(|(site, _)| Origin::OPEN.anchor(Origin::ROOT, *site).same_frames(origin))
                .map(|(_, place)| place)
                .collect();
            if let [place] = anchored[..] {
                return Some(place.clone());
            }
        }
        match &calls[..] {
            [(_, place)] => Some(place.clone()),
            _ => None,
        }
    }
}

/// Records, for each element under `element` and the element itself, the
/// nearest instance evaluation made that holds it ([`Classifier::made`]).
fn collect_made(
    element: &Element,
    around: Option<(Origin, Span)>,
    out: &mut HashMap<Location, (Origin, Span)>,
) {
    // The document model marks what it made in a location's top two bits;
    // evaluation's are `0`.
    let evaluated = element.location.instance >> 62 == 0;
    let made = if evaluated {
        Some((element.origin, element.span))
    } else {
        around
    };
    if let Some(made) = made {
        out.insert(element.location, made);
    }
    for (_, value) in element.fields.iter() {
        collect_value(value, made, out);
    }
}

/// Collects the elements a field's value holds: in content, slots'
/// bodies, arrays and dictionaries.
fn collect_value(
    value: &Value,
    made: Option<(Origin, Span)>,
    out: &mut HashMap<Location, (Origin, Span)>,
) {
    match value {
        Value::Content(content) => collect_content(content, made, out),
        Value::Array(items) => {
            for item in items.iter() {
                collect_value(item, made, out);
            }
        }
        Value::Dict(dict) => {
            for (_, item) in dict.iter() {
                collect_value(item, made, out);
            }
        }
        _ => {}
    }
}

fn collect_content(
    content: &folio_core::eval::Content,
    made: Option<(Origin, Span)>,
    out: &mut HashMap<Location, (Origin, Span)>,
) {
    for node in content.nodes() {
        match node {
            Node::Element(child) => collect_made(child, made, out),
            Node::Slot(slot) => collect_content(&slot.body, made, out),
            _ => {}
        }
    }
}

/// The index of each loop's iteration, outermost first, whose origin is
/// `origin`: content made in the innermost of `loops`, at the top level
/// of evaluation (outside any function). `None` when no iteration within
/// [`ITERATION_BUDGET`] has it.
fn iterations(loops: &[&LinkedNode<'_>], origin: Origin) -> Option<Vec<u64>> {
    fn search(
        loops: &[&LinkedNode<'_>],
        at: Origin,
        target: Origin,
        budget: &mut u64,
        nested: bool,
        found: &mut Vec<u64>,
    ) -> bool {
        let Some((first, rest)) = loops.split_first() else {
            return at.same_frames(target);
        };
        let span = first.span();
        let mut index = 0;
        while *budget > 0 {
            *budget -= 1;
            let inner = at.within(Frame::Iteration {
                span,
                index,
                item: 0,
            });
            found.push(index);
            if search(rest, inner, target, budget, nested, found) {
                return true;
            }
            found.pop();
            index += 1;
            // Nested loops try each loop's first iterations only, so that
            // an inner loop cannot spend the budget of the outer's later
            // iterations.
            if nested && index >= 1 << 10 {
                break;
            }
        }
        false
    }
    let mut budget = ITERATION_BUDGET;
    let mut found = Vec::new();
    search(
        loops,
        Origin::ROOT,
        origin,
        &mut budget,
        loops.len() > 1,
        &mut found,
    )
    .then_some(found)
}

/// Collects the calls in a file of a function by its name, `f(..)` or
/// `module.f(..)`.
fn collect_calls(node: &LinkedNode<'_>, name: &str, f: &mut dyn FnMut(&LinkedNode<'_>)) {
    if let Some(call) = node.cast::<ast::FuncCall<'_>>() {
        let named = match call.callee() {
            ast::Expr::Ident(ident) => ident.get() == name,
            ast::Expr::FieldAccess(access) => access.field().get() == name,
            _ => false,
        };
        if named {
            f(node);
        }
    }
    for child in node.children() {
        collect_calls(&child, name, f);
    }
}

/// A value read from a data file: the file, how it is read, and the keys
/// and indices from the file's value to it.
#[derive(Debug, Clone)]
struct DataRef {
    file: ProjectPath,
    format: Format,
    steps: Vec<Step>,
}

/// How a data file is read.
#[derive(Debug, Copy, Clone, Eq, PartialEq)]
enum Format {
    /// By `csv(..)`, with its delimiter: an array of rows, each an array
    /// of fields.
    Csv(char),
    /// By `json(..)`.
    Json,
}

/// A step into a value: a key of a dictionary or an index of an array.
#[derive(Debug, Clone)]
enum Step {
    Key(EcoString),
    Index(u64),
}

impl DataRef {
    /// The bytes of the file that hold the value.
    fn locate(&self, bytes: &[u8]) -> Option<Range<usize>> {
        let skip = if bytes.starts_with(b"\xEF\xBB\xBF") {
            3
        } else {
            0
        };
        let text = std::str::from_utf8(&bytes[skip..]).ok()?;
        let range = match self.format {
            Format::Csv(delimiter) => {
                let records = csv_records(text, delimiter);
                match self.steps[..] {
                    [Step::Index(row)] => records.get(usize::try_from(row).ok()?)?.0.clone(),
                    [Step::Index(row), Step::Index(field)] => records
                        .get(usize::try_from(row).ok()?)?
                        .1
                        .get(usize::try_from(field).ok()?)?
                        .clone(),
                    _ => return None,
                }
            }
            Format::Json => json_at(text, &self.steps)?,
        };
        Some(range.start + skip..range.end + skip)
    }
}

/// The value of the item of the innermost of `loops` (outermost first) in
/// the iterations `indices`, where the loop iterates over a data file.
fn row_of(
    source: &Source,
    file: &ProjectPath,
    loops: &[&LinkedNode<'_>],
    indices: &[u64],
) -> Option<DataRef> {
    let mut items: HashMap<EcoString, DataRef> = HashMap::new();
    let mut row = None;
    for (node, &index) in loops.iter().zip(indices) {
        row = None;
        let Some(for_loop) = node.cast::<ast::ForLoop<'_>>() else {
            continue;
        };
        let ast::Pattern::Normal(ast::Expr::Ident(name)) = for_loop.pattern() else {
            continue;
        };
        let name = name.get().clone();
        match resolve(source, file, for_loop.iterable(), node.offset(), &items, 0) {
            Some(mut item) => {
                item.steps.push(Step::Index(index));
                items.insert(name, item.clone());
                row = Some(item);
            }
            None => {
                items.remove(&name);
            }
        }
    }
    row
}

/// The data an expression reads, written before the offset `before` of
/// `source` (the content file `file`), with the items of the loops around
/// it: a call of `csv` or `json` on a literal path, a variable bound to
/// one by `let` outside any function, a field of one, or a loop's item.
fn resolve(
    source: &Source,
    file: &ProjectPath,
    expr: ast::Expr<'_>,
    before: usize,
    items: &HashMap<EcoString, DataRef>,
    depth: u32,
) -> Option<DataRef> {
    if depth > 16 {
        return None;
    }
    match expr {
        ast::Expr::Parenthesized(inner) => {
            resolve(source, file, inner.expr(), before, items, depth + 1)
        }
        ast::Expr::FieldAccess(access) => {
            let mut data = resolve(source, file, access.target(), before, items, depth + 1)?;
            data.steps.push(Step::Key(access.field().get().clone()));
            Some(data)
        }
        ast::Expr::FuncCall(call) => {
            let ast::Expr::Ident(callee) = call.callee() else {
                return None;
            };
            let format = match callee.get().as_str() {
                "csv" => Format::Csv(csv_delimiter(call.args())?),
                "json" => Format::Json,
                _ => return None,
            };
            let ast::Arg::Pos(ast::Expr::Str(path)) = call.args().items().next()? else {
                return None;
            };
            Some(DataRef {
                file: file.join(path.get().as_str())?,
                format,
                steps: Vec::new(),
            })
        }
        ast::Expr::Ident(name) => {
            if let Some(item) = items.get(name.get()) {
                return Some(item.clone());
            }
            let (offset, init) = binding(&LinkedNode::new(source.root()), name.get(), before)?;
            let init = LinkedNode::new(source.root()).find(init)?;
            resolve(
                source,
                file,
                init.cast::<ast::Expr<'_>>()?,
                offset,
                &HashMap::new(),
                depth + 1,
            )
        }
        _ => None,
    }
}

/// The delimiter a call of `csv` gives, `,` by default; `None` for one
/// that is not a literal of one character.
fn csv_delimiter(args: ast::Args<'_>) -> Option<char> {
    let given = args.items().find_map(|arg| match arg {
        ast::Arg::Named(named) if named.name().get() == "delimiter" => Some(named.expr()),
        _ => None,
    });
    let Some(given) = given else {
        return Some(',');
    };
    let ast::Expr::Str(text) = given else {
        return None;
    };
    let text = text.get();
    let mut chars = text.chars();
    let c = chars.next()?;
    chars.next().is_none().then_some(c)
}

/// The last `let name = ..` written before `before` outside any function:
/// its offset and the span of its value.
fn binding(node: &LinkedNode<'_>, name: &str, before: usize) -> Option<(usize, Span)> {
    let mut found = None;
    fn walk(node: &LinkedNode<'_>, name: &str, before: usize, found: &mut Option<(usize, Span)>) {
        if node.offset() >= before || node.kind() == SyntaxKind::Closure {
            return;
        }
        if let Some(binding) = node.cast::<ast::LetBinding<'_>>()
            && let ast::LetBindingKind::Normal(ast::Pattern::Normal(ast::Expr::Ident(ident))) =
                binding.kind()
            && ident.get() == name
            && let Some(init) = binding.init()
        {
            *found = Some((node.offset(), init.span()));
        }
        for child in node.children() {
            walk(&child, name, before, found);
        }
    }
    walk(node, name, before, &mut found);
    found
}

/// The records of a CSV text as `csv(..)` reads them, each with its bytes
/// (without its line break) and those of its fields (quotes included).
fn csv_records(text: &str, delimiter: char) -> Vec<(Range<usize>, Vec<Range<usize>>)> {
    let mut records = Vec::new();
    let mut fields = Vec::new();
    let mut record_start = 0;
    let mut field_start = 0;
    let mut quoted = false;
    let mut any = false;
    let mut chars = text.char_indices().peekable();
    while let Some((i, c)) = chars.next() {
        any = true;
        let next = i + c.len_utf8();
        if quoted {
            if c == '"' {
                if chars.peek().is_some_and(|&(_, c)| c == '"') {
                    chars.next();
                } else {
                    quoted = false;
                }
            }
        } else if c == '"' {
            quoted = true;
        } else if c == delimiter {
            fields.push(field_start..i);
            field_start = next;
        } else if c == '\n' {
            let end = if text[..i].ends_with('\r') { i - 1 } else { i };
            fields.push(field_start..end);
            records.push((record_start..end, std::mem::take(&mut fields)));
            record_start = next;
            field_start = next;
            any = false;
        }
    }
    if any {
        fields.push(field_start..text.len());
        records.push((record_start..text.len(), fields));
    }
    records
}

/// The bytes of the value of a JSON text that `steps` lead to.
fn json_at(text: &str, steps: &[Step]) -> Option<Range<usize>> {
    let mut json = Json {
        bytes: text.as_bytes(),
        pos: 0,
    };
    json.space();
    for step in steps {
        match step {
            Step::Key(key) => {
                json.expect(b'{')?;
                loop {
                    json.space();
                    let name = json.string()?;
                    json.space();
                    json.expect(b':')?;
                    json.space();
                    if name == key.as_str() {
                        break;
                    }
                    json.value(0)?;
                    json.space();
                    json.expect(b',')?;
                }
            }
            Step::Index(index) => {
                json.expect(b'[')?;
                for n in 0.. {
                    json.space();
                    if n == *index {
                        break;
                    }
                    json.value(0)?;
                    json.space();
                    json.expect(b',')?;
                }
            }
        }
    }
    let start = json.pos;
    json.value(0)?;
    Some(start..json.pos)
}

/// A reader of JSON text that skips values to find where they are.
struct Json<'a> {
    bytes: &'a [u8],
    pos: usize,
}

impl Json<'_> {
    fn peek(&self) -> Option<u8> {
        self.bytes.get(self.pos).copied()
    }

    fn space(&mut self) {
        while self.peek().is_some_and(|c| c.is_ascii_whitespace()) {
            self.pos += 1;
        }
    }

    fn expect(&mut self, c: u8) -> Option<()> {
        (self.peek()? == c).then(|| self.pos += 1)
    }

    /// Reads a string, with its escapes read as far as a key needs.
    fn string(&mut self) -> Option<String> {
        self.expect(b'"')?;
        let mut out = Vec::new();
        loop {
            let c = self.peek()?;
            self.pos += 1;
            match c {
                b'"' => return String::from_utf8(out).ok(),
                b'\\' => {
                    let escaped = self.peek()?;
                    self.pos += 1;
                    match escaped {
                        b'n' => out.push(b'\n'),
                        b't' => out.push(b'\t'),
                        b'r' => out.push(b'\r'),
                        b'b' => out.push(8),
                        b'f' => out.push(12),
                        b'u' => {
                            let hex = std::str::from_utf8(self.bytes.get(self.pos..self.pos + 4)?)
                                .ok()?;
                            self.pos += 4;
                            let c = char::from_u32(u32::from_str_radix(hex, 16).ok()?)
                                .unwrap_or(char::REPLACEMENT_CHARACTER);
                            out.extend_from_slice(c.encode_utf8(&mut [0; 4]).as_bytes());
                        }
                        other => out.push(other),
                    }
                }
                other => out.push(other),
            }
        }
    }

    /// Skips a value.
    fn value(&mut self, depth: u32) -> Option<()> {
        if depth > 256 {
            return None;
        }
        match self.peek()? {
            b'"' => self.string().map(drop),
            open @ (b'{' | b'[') => {
                let close = if open == b'{' { b'}' } else { b']' };
                self.pos += 1;
                self.space();
                if self.peek()? == close {
                    self.pos += 1;
                    return Some(());
                }
                loop {
                    self.space();
                    if open == b'{' {
                        self.string()?;
                        self.space();
                        self.expect(b':')?;
                        self.space();
                    }
                    self.value(depth + 1)?;
                    self.space();
                    match self.peek()? {
                        b',' => self.pos += 1,
                        c if c == close => {
                            self.pos += 1;
                            return Some(());
                        }
                        _ => return None,
                    }
                }
            }
            _ => {
                let start = self.pos;
                while self
                    .peek()
                    .is_some_and(|c| !matches!(c, b',' | b'}' | b']') && !c.is_ascii_whitespace())
                {
                    self.pos += 1;
                }
                (self.pos > start).then_some(())
            }
        }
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
    path: &ProjectPath,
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
