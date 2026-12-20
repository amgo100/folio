//! Renaming a label across content and stylesheets (SPEC §12.3): the
//! language server's rename, and any other front end's.
//!
//! A label is written in content where it is defined, after an element
//! (`<fig:ball>`) or as its `id` field (`id: <fig:ball>`, `id: "fig:ball"`),
//! and where it is used: a reference (`@fig:ball`, `@fig:ball[Fig.]`), a
//! label value such as `#ref(<fig:ball>, form: "page")`, a `ref` field or a
//! trigger (`on(<timer>)`), and a published value (`<timer>.remaining`). A
//! stylesheet names it in an id selector (`#{fig:ball}`), in the overrides
//! sheet and any other. [`occurrences`] finds them all on the syntax trees
//! of the world's sources, which are the editor's buffers where it has them
//! open; a citation key (`#cite(<key>)`) names an entry of a bibliography,
//! not a label, and is left alone (SPEC §4.5).
//!
//! [`rename`] answers the text edits of each file ([`Edits`]), as
//! [`crate::promote`] does. It refuses a name that is not a label, and a
//! name the project already uses in any of these places, or that an
//! element of a variant's document has, as one a script computes
//! (`id: "q" + str(n)`): it would join the renamed element to another's
//! references or rules, or make a reference or a rule that names nothing
//! start to resolve (D-1154-1). It refuses, too, to rename a label that
//! only a script gives an element, since the edits would leave the element
//! its old name. Files the loader leaves out, hidden ones, are not read,
//! though an editor may have one open.

use std::collections::{BTreeMap, BTreeSet};
use std::fmt::{self, Display, Formatter};
use std::ops::Range;

use ecow::{EcoString, eco_format};
use folio_syntax::ast;
use folio_syntax::{LinkedNode, Side, Span, SyntaxKind, is_valid_label_literal_id};

use folio_core::eval::{Element, Node, Value};

use crate::World;

pub use folio_syntax::fmt::{Edit, Edits};

/// How a label is written where it occurs.
#[derive(Debug, Copy, Clone, Eq, PartialEq, Hash)]
#[non_exhaustive]
pub enum OccurrenceKind {
    /// A label that labels what it is written for: `<fig:ball>` after an
    /// element or a formula's line, or as an `id` field.
    Label,
    /// A label as another value: `#ref(<fig:ball>)`, a `ref` field, a
    /// trigger `on(<timer>)` or a published value `<timer>.remaining`.
    Value,
    /// The string of an element's `id` field: `id: "fig:ball"`.
    Id,
    /// A reference: `@fig:ball`.
    Reference,
    /// An id selector of a stylesheet: `#{fig:ball}`.
    Selector,
}

/// A place where a label is written.
#[derive(Debug, Clone, Eq, PartialEq, Hash)]
pub struct Occurrence {
    /// The source's project path.
    pub path: EcoString,
    /// The bytes of the label's name in the source's text, without the
    /// punctuation around it (`<`, `>`, `@`, `#{`, `}`, quotes).
    pub range: Range<usize>,
    /// How it is written.
    pub kind: OccurrenceKind,
}

/// The label at a byte of a source, and the bytes of its name there: the
/// cursor stands on its name or the punctuation around it, or just after
/// it. `None` where no label is written.
pub fn label_at(world: &World, path: &str, byte: usize) -> Option<(EcoString, Range<usize>)> {
    let keys = Keys::of(world);
    // A hidden file is no part of the project, so nothing is renamed in it.
    if is_hidden(path) {
        return None;
    }
    let source = world.source(path)?;
    let root = LinkedNode::new(source.root());
    // The leaf after the cursor first, then the one it ends: a cursor just
    // after a name still names it.
    [Side::After, Side::Before]
        .into_iter()
        .filter_map(|side| root.leaf_at(byte, side))
        .find_map(|leaf| {
            // The `#{` and `}` of an id selector stand for its name.
            let selector = leaf.parent().filter(|p| p.kind() == SyntaxKind::IdSelector);
            let leaf = match selector
                .and_then(|s| s.children().find(|c| c.kind() == SyntaxKind::LabelName))
            {
                Some(name) => name,
                None => leaf,
            };
            // LaTeX math may write several labels: the one at the cursor.
            let tex = leaf.kind() == SyntaxKind::TexText;
            written(&leaf, &keys).into_iter().find(|(_, range, _)| {
                // `\label{` and `}` stand for the name.
                !tex || (range.start.saturating_sub(7) <= byte && byte <= range.end + 1)
            })
        })
        .map(|(name, range, _)| (name, range))
}

/// Every place in the world's sources where `label` is written, by path
/// and position.
pub fn occurrences(world: &World, label: &str) -> Vec<Occurrence> {
    let keys = Keys::of(world);
    let mut found = Vec::new();
    for path in world.source_paths() {
        // The loader leaves hidden files out of a project; an editor's
        // buffer of one is no part of it either.
        if is_hidden(path.as_str()) {
            continue;
        }
        let Some(source) = world.source(path.as_str()) else {
            continue;
        };
        let path = EcoString::from(path.as_str());
        visit(&LinkedNode::new(source.root()), &mut |node| {
            for (name, range, kind) in written(node, &keys) {
                if name != label {
                    continue;
                }
                found.push(Occurrence {
                    path: path.clone(),
                    range,
                    kind,
                });
            }
        });
    }
    found
}

/// Every label the world's sources write for an element, with where: its
/// definitions (`<fig:ball>` after an element or a formula's line, `id:`,
/// `\label{..}`), by path and position. Labels a script computes are not
/// written, so not listed.
pub fn labels(world: &World) -> Vec<(EcoString, Occurrence)> {
    let keys = Keys::of(world);
    let mut found = Vec::new();
    for path in world.source_paths() {
        if is_hidden(path.as_str()) {
            continue;
        }
        let Some(source) = world.source(path.as_str()) else {
            continue;
        };
        let path = EcoString::from(path.as_str());
        visit(&LinkedNode::new(source.root()), &mut |node| {
            for (name, range, kind) in written(node, &keys) {
                if matches!(kind, OccurrenceKind::Label | OccurrenceKind::Id) {
                    let occurrence = Occurrence {
                        path: path.clone(),
                        range,
                        kind,
                    };
                    found.push((name, occurrence));
                }
            }
        });
    }
    found
}

/// What renaming a label changes.
#[derive(Debug, Clone, Eq, PartialEq)]
pub struct Rename {
    /// The label renamed.
    pub from: EcoString,
    /// Its new name.
    pub to: EcoString,
    /// The edits of each file, by project path, in path order.
    pub files: Vec<(EcoString, Edits)>,
}

/// Why a label cannot be renamed.
#[derive(Debug, Clone, Eq, PartialEq)]
#[non_exhaustive]
pub enum RenameError {
    /// No label is written at the place.
    NoLabel,
    /// The new name is not a label.
    Invalid(EcoString),
    /// The project already uses the new name: at a place, as `path:line`,
    /// where an element's label is written, or else where a reference or
    /// rule names it; or, when `None`, as the label an element of a
    /// variant's document has from a script.
    InUse(EcoString, Option<EcoString>),
    /// A build's document could not be evaluated, so the labels its
    /// scripts give are not known.
    Unevaluated,
    /// A script gives the label to its element: no label is written where
    /// it is defined, so renaming its references would leave them naming
    /// nothing.
    Computed(EcoString),
}

impl Display for RenameError {
    fn fmt(&self, f: &mut Formatter<'_>) -> fmt::Result {
        match self {
            Self::NoLabel => f.write_str("there is no label here to rename"),
            Self::Invalid(name) => write!(
                f,
                "`{name}` is not a label: a label consists of letters, digits, `-`, `_` and \
                 `:`, starts with a letter, digit or `_`, and does not end with `:` or `-`"
            ),
            Self::InUse(name, Some(at)) => write!(
                f,
                "the label `{name}` is already used at {at}: choose a name the project does not use"
            ),
            Self::InUse(name, None) => write!(
                f,
                "an element already has the label `{name}`, which a script gives it: choose a \
                 name the project does not use"
            ),
            Self::Unevaluated => f.write_str(
                "the document could not be evaluated, so the labels its scripts give are not \
                 known: fix its errors and rename again",
            ),
            Self::Computed(name) => write!(
                f,
                "the label `{name}` reaches its element through a script, not written where \
                 the element is: change it where the script makes or binds it"
            ),
        }
    }
}

impl std::error::Error for RenameError {}

/// Renames the label written at a byte of a source to `to`, in every
/// source of the world: its definition, its references and the rules that
/// select it.
pub fn rename(world: &World, path: &str, byte: usize, to: &str) -> Result<Rename, RenameError> {
    let (from, _) = label_at(world, path, byte).ok_or(RenameError::NoLabel)?;
    rename_label(world, &from, to)
}

/// Renames `from` to `to` in every source of the world.
pub fn rename_label(world: &World, from: &str, to: &str) -> Result<Rename, RenameError> {
    if !is_valid_label_literal_id(to) {
        return Err(RenameError::Invalid(to.into()));
    }
    let mut files: Vec<(EcoString, Edits)> = Vec::new();
    if from != to {
        // Where the name is in use: where an element's label is written,
        // or else where a script gives it to an element, or else a
        // reference or rule that names it (#1244).
        let taken = occurrences(world, to);
        let place = |at: &Occurrence| {
            let line = world
                .source(&at.path)
                .map_or(0, |s| s.text()[..at.range.start].matches('\n').count() + 1);
            Some(ecow::eco_format!("{}:{line}", at.path))
        };
        let defined = taken
            .iter()
            .find(|o| matches!(o.kind, OccurrenceKind::Label | OccurrenceKind::Id));
        if let Some(at) = defined {
            return Err(RenameError::InUse(to.into(), place(at)));
        }
        let labels = document_labels(world);
        if let Ok((given, _)) = &labels
            && given.contains_key(to)
        {
            return Err(RenameError::InUse(to.into(), None));
        }
        if let Some(at) = taken.first() {
            return Err(RenameError::InUse(to.into(), place(at)));
        }
        let (given, read) = labels?;
        let found = occurrences(world, from);
        // Every element that has the label, in every build, has it from a
        // place the rename edits: written in it or after it, in a file a
        // build reads.
        let snapshot = world.snapshot();
        let from_written = |span: &Span| {
            let Some(at) = crate::diag::locate(&snapshot, (*span).into()) else {
                return false;
            };
            let Some(source) = world.source(&at.path) else {
                return false;
            };
            found.iter().any(|o| {
                matches!(o.kind, OccurrenceKind::Label | OccurrenceKind::Id)
                    && o.path == at.path
                    && read.contains(&o.path)
                    && (at.bytes.start <= o.range.start && o.range.end <= at.bytes.end
                        || o.range.start > at.bytes.end
                            && source.text()[at.bytes.end..o.range.start - 1]
                                .trim()
                                .is_empty())
            })
        };
        if given
            .get(from)
            .is_some_and(|spans| !spans.iter().all(from_written))
        {
            return Err(RenameError::Computed(from.into()));
        }
        for occurrence in found {
            if files.last().is_none_or(|(p, _)| *p != occurrence.path) {
                files.push((occurrence.path.clone(), Edits::new()));
            }
            let (_, edits) = files.last_mut().expect("just pushed");
            edits.replace(occurrence.range, to);
        }
    }
    Ok(Rename {
        from: from.into(),
        to: to.into(),
        files,
    })
}

/// The labels the elements of every build's document have, in each
/// version of a shuffled paper, and the lines of their formulas, however
/// they were given; and the sources the builds read. A document that
/// cannot be evaluated, or holds a construct that failed to (an `error`
/// marker), refuses the rename: the labels its scripts give are not known.
/// Each label is listed with the elements that have it, by span: for a
/// formula's line, the formula's element.
type Labels = (BTreeMap<EcoString, Vec<Span>>, BTreeSet<EcoString>);

/// See [`Labels`].
fn document_labels(world: &World) -> Result<Labels, RenameError> {
    type Out = BTreeMap<EcoString, Vec<Span>>;
    fn in_element(element: &Element, out: &mut Out) {
        // A failed construct may have given labels: none is known.
        if element.name.namespace.is_none() && element.name.name.as_str() == "error" {
            out.entry(ERROR.into()).or_default();
        }
        if let Some(label) = &element.label {
            out.entry(label.clone()).or_default().push(element.span);
        }
        for (_, value) in element.fields.iter() {
            in_value(value, element.span, out);
        }
    }
    fn in_value(value: &Value, owner: Span, out: &mut Out) {
        match value {
            Value::Content(content) => {
                for node in content.nodes() {
                    match node {
                        Node::Element(child) => in_element(child, out),
                        Node::Slot(slot) => {
                            in_value(&Value::Content(slot.body.clone()), owner, out)
                        }
                        _ => {}
                    }
                }
            }
            // The labels of a display's lines.
            Value::Math(formula) => {
                for line in formula.lines() {
                    if let Some(label) = &line.label {
                        out.entry(label.name.clone()).or_default().push(owner);
                    }
                }
            }
            Value::Array(items) => items.iter().for_each(|v| in_value(v, owner, out)),
            Value::Dict(dict) => dict.iter().for_each(|(_, v)| in_value(v, owner, out)),
            _ => {}
        }
    }
    let builds = world.versioned_builds();
    let mut read = BTreeSet::new();
    for build in &builds {
        let (files, _) = crate::sources_read(world, build).map_err(|_| RenameError::Unevaluated)?;
        read.extend(files.iter().map(|f| EcoString::from(f.path.as_str())));
    }
    let mut keys: Vec<_> = builds
        .into_iter()
        .map(|build| (build.variant, build.version))
        .collect();
    keys.dedup();
    let mut out = BTreeMap::new();
    for (variant, version) in keys {
        let document = crate::stage(world, || {
            folio_core::model::document(
                world.db(),
                world.project(),
                variant.clone(),
                version.clone(),
            )
            .clone()
        });
        match document {
            Ok(Some(document)) => in_element(&document.root, &mut out),
            _ => return Err(RenameError::Unevaluated),
        }
    }
    if out.remove(ERROR).is_some() {
        return Err(RenameError::Unevaluated);
    }
    Ok((out, read))
}

/// What [`document_labels`] collects for an `error` marker: no label can
/// be written so.
const ERROR: &str = " error";

/// Calls `f` on `node` and everything inside it, in order.
fn visit(node: &LinkedNode<'_>, f: &mut impl FnMut(&LinkedNode<'_>)) {
    f(node);
    for child in node.children() {
        visit(&child, f);
    }
}

/// Whether a project path is hidden, as the loader leaves such files out of
/// a project: one of its parts starts with a dot.
fn is_hidden(path: &str) -> bool {
    path.split('/').any(|part| part.starts_with('.'))
}

/// The labels a node writes, the bytes of each name and how each is
/// written: a label, reference or label name leaf, the string of an `id`
/// field, or the `\label{..}` commands of LaTeX math.
fn written(node: &LinkedNode<'_>, keys: &Keys) -> Vec<(EcoString, Range<usize>, OccurrenceKind)> {
    if node.kind() == SyntaxKind::TexText {
        return tex_labels(node.leaf_text())
            .map(|(name, range)| {
                let at = node.offset();
                (
                    name.into(),
                    at + range.start..at + range.end,
                    OccurrenceKind::Label,
                )
            })
            .collect();
    }
    written_once(node, keys).into_iter().collect()
}

/// The names of the `\label{..}` commands of LaTeX math, with their bytes
/// in its text, where they are valid labels.
fn tex_labels(text: &str) -> impl Iterator<Item = (&str, Range<usize>)> {
    text.match_indices("\\label")
        .filter_map(move |(at, command)| {
            // `\\label` is a line break and text; after `%` on its line, a
            // comment.
            let trailing = |t: &str| t.len() - t.trim_end_matches('\\').len();
            let before = &text[..at];
            let line = &before[before.rfind('\n').map_or(0, |i| i + 1)..];
            let commented = line
                .match_indices('%')
                .any(|(i, _)| trailing(&line[..i]) % 2 == 0);
            if trailing(before) % 2 == 1 || commented {
                return None;
            }
            let rest = &text[at + command.len()..];
            // `\labelx` is another command.
            if rest.starts_with(|c: char| c.is_ascii_alphabetic()) {
                return None;
            }
            let spaces = rest.len() - rest.trim_start().len();
            let inner = rest[spaces..].strip_prefix('{')?;
            let name = &inner[..inner.find('}')?];
            let start = at + command.len() + spaces + 1;
            is_valid_label_literal_id(name).then_some((name, start..start + name.len()))
        })
}

/// [`written`] for a node that writes one label at most.
fn written_once(
    node: &LinkedNode<'_>,
    keys: &Keys,
) -> Option<(EcoString, Range<usize>, OccurrenceKind)> {
    let range = node.range();
    match node.kind() {
        SyntaxKind::Label if !keys.is_key(node) => {
            let name = node.get().cast::<ast::Label<'_>>()?.get();
            let start = range.start + 1;
            let kind = if labels_its_own(node) {
                OccurrenceKind::Label
            } else {
                OccurrenceKind::Value
            };
            Some((name.into(), start..start + name.len(), kind))
        }
        SyntaxKind::RefMarker => {
            let name = node.leaf_text().strip_prefix('@')?;
            (!name.is_empty()).then(|| {
                let start = range.start + 1;
                (
                    name.into(),
                    start..start + name.len(),
                    OccurrenceKind::Reference,
                )
            })
        }
        SyntaxKind::LabelName => {
            let parent = node.parent()?;
            (parent.kind() == SyntaxKind::IdSelector).then(|| {
                (
                    node.leaf_text().clone(),
                    range.clone(),
                    OccurrenceKind::Selector,
                )
            })
        }
        SyntaxKind::Str => {
            let named = node.parent()?.cast::<ast::Named<'_>>()?;
            let in_args = node.parent()?.parent()?.kind() == SyntaxKind::Args;
            if !in_args || named.name().get() != "id" {
                return None;
            }
            let text = node.leaf_text();
            let name = text.strip_prefix('"')?.strip_suffix('"')?;
            // A string with escapes is no label as written.
            is_valid_label_literal_id(name).then(|| {
                let start = range.start + 1;
                (name.into(), start..start + name.len(), OccurrenceKind::Id)
            })
        }
        _ => None,
    }
}

/// Whether a label labels what it is written for, in markup or a formula
/// or as an `id` field, rather than standing as a value.
fn labels_its_own(label: &LinkedNode<'_>) -> bool {
    let Some(parent) = label.parent() else {
        return true;
    };
    match parent.kind() {
        // The `id` argument of a call, not a dictionary's key.
        SyntaxKind::Named => {
            parent
                .cast::<ast::Named<'_>>()
                .is_some_and(|n| n.name().get() == "id")
                && parent
                    .parent()
                    .is_some_and(|p| p.kind() == SyntaxKind::Args)
        }
        SyntaxKind::Markup | SyntaxKind::Equation => true,
        // A line's label, not one in a math call's argument.
        SyntaxKind::Math => parent
            .parent()
            .is_some_and(|p| p.kind() == SyntaxKind::Equation),
        _ => false,
    }
}

/// The calls whose labels name no element but keys of a component's
/// data, such as `#cite(<key>)`'s entry of a bibliography: the elements of
/// the components' reference text (D-1586-1), unqualified and qualified,
/// each with its fields of type `ref`.
#[derive(Debug, Default)]
struct Keys(Vec<(EcoString, Vec<EcoString>)>);

impl Keys {
    /// The reference-text elements of the components a world uses.
    fn of(world: &World) -> Self {
        let mut out = Vec::new();
        let host = folio_core::db::component_host(world.db(), world.project()).as_ref();
        for component in host.into_iter().flat_map(|h| h.components()) {
            let namespace = component.manifest.namespace();
            for decl in &component.declarations.references {
                for element in &decl.elements {
                    let Some(schema) = component.element(element.as_str()) else {
                        continue;
                    };
                    let fields: Vec<EcoString> = schema
                        .fields
                        .iter()
                        .filter(|f| f.ty == folio_component::FieldType::Ref)
                        .map(|f| f.name.as_str().into())
                        .collect();
                    if fields.is_empty() {
                        continue;
                    }
                    out.push((element.as_str().into(), fields.clone()));
                    out.push((eco_format!("{namespace}.{element}"), fields));
                }
            }
        }
        Self(out)
    }

    /// Whether a label is a key such a call is given, positionally or by
    /// its field's name: `#cite(<key>)`, `#cite(key: <key>)`.
    fn is_key(&self, label: &LinkedNode<'_>) -> bool {
        if self.0.is_empty() {
            return false;
        }
        let mut parent = label.parent();
        let mut field = None;
        if let Some(named) = parent.filter(|p| p.kind() == SyntaxKind::Named) {
            field = named
                .cast::<ast::Named<'_>>()
                .map(|n| EcoString::from(n.name().get().as_str()));
            parent = named.parent();
        }
        let Some(args) = parent.filter(|p| p.kind() == SyntaxKind::Args) else {
            return false;
        };
        let Some(call) = args.parent().and_then(|c| c.cast::<ast::FuncCall<'_>>()) else {
            return false;
        };
        let callee = match call.callee() {
            ast::Expr::Ident(i) => EcoString::from(i.get().as_str()),
            ast::Expr::FieldAccess(access) => match access.target() {
                ast::Expr::Ident(ns) => eco_format!("{}.{}", ns.get(), access.field().get()),
                _ => return false,
            },
            _ => return false,
        };
        self.0.iter().any(|(name, fields)| {
            *name == callee && field.as_ref().is_none_or(|f| fields.contains(f))
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn world_of(sources: &[(&str, &str)]) -> World {
        let manifest = "[project]\nentry = \"main.fol\"\nedition = \"2027\"\ncompiler = \"0.0.0\"\n\n\
             [components]\ncitations = {}\n";
        let mut world = World::builder().build(manifest, None).unwrap();
        for (path, text) in sources {
            world.set_source(path, text).unwrap();
        }
        world
    }

    #[test]
    fn every_form_is_found_and_renamed() {
        let main = "#figure[A] <fig:a>\n\nSee @fig:a[Fig.] on #ref(<fig:a>, form: \"page\").\n\n\
                    #figure(id: \"fig:a2\")[B]\n\n#cite(<fig:a>)\n";
        let sheet = "#{fig:a} { width: 40%; }\n";
        let world = world_of(&[("main.fol", main), ("styles/overrides.fsty", sheet)]);
        let found = occurrences(&world, "fig:a");
        let kinds: Vec<_> = found.iter().map(|o| (o.path.as_str(), o.kind)).collect();
        assert_eq!(
            kinds,
            [
                ("main.fol", OccurrenceKind::Label),
                ("main.fol", OccurrenceKind::Reference),
                ("main.fol", OccurrenceKind::Value),
                ("styles/overrides.fsty", OccurrenceKind::Selector),
            ]
        );
        let at = main.find("@fig:a").unwrap() + 3;
        let renamed = rename(&world, "main.fol", at, "fig:ball").unwrap();
        let texts: Vec<(&str, String)> = renamed
            .files
            .iter()
            .map(|(path, edits)| {
                let text = world.source(path).unwrap().text().to_owned();
                (path.as_str(), edits.apply(&text))
            })
            .collect();
        assert_eq!(
            texts[0].1,
            "#figure[A] <fig:ball>\n\nSee @fig:ball[Fig.] on #ref(<fig:ball>, form: \"page\").\n\n\
             #figure(id: \"fig:a2\")[B]\n\n#cite(<fig:a>)\n"
        );
        assert_eq!(texts[1].1, "#{fig:ball} { width: 40%; }\n");
        // The `id` string is a label of its own.
        assert_eq!(occurrences(&world, "fig:a2")[0].kind, OccurrenceKind::Id);
    }

    #[test]
    fn a_name_in_use_or_not_a_label_is_refused() {
        let main = "#figure[A] <a>\n\n#figure[B] <b>\n\nSee @c.\n";
        let world = world_of(&[("main.fol", main)]);
        assert!(matches!(
            rename(&world, "main.fol", 13, "b"),
            Err(RenameError::InUse(..))
        ));
        // The refusal names where the label is written, not a reference
        // before it (#1244).
        let main = "See @b.\n\n#figure[A] <a>\n\n#figure[B] <b>\n";
        let refs_first = world_of(&[("main.fol", main)]);
        let at = main.find("<a>").unwrap() + 1;
        assert_eq!(
            rename(&refs_first, "main.fol", at, "b"),
            Err(RenameError::InUse("b".into(), Some("main.fol:5".into())))
        );
        // A reference that names nothing yet would start to resolve.
        assert!(matches!(
            rename(&world, "main.fol", 13, "c"),
            Err(RenameError::InUse(..))
        ));
        assert!(matches!(
            rename(&world, "main.fol", 13, "x:"),
            Err(RenameError::Invalid(_))
        ));
        assert_eq!(
            rename(&world, "main.fol", 0, "x"),
            Err(RenameError::NoLabel)
        );
        // The same name is no change.
        assert!(
            rename(&world, "main.fol", 13, "a")
                .unwrap()
                .files
                .is_empty()
        );
        // Labels a script gives: a rename to one is refused, and so is a
        // rename of one, which would leave its element the old name.
        let main = "#let t = \"fig:z\"\n#figure(id: t)[A]\n\nSee @fig:z.\n\n\
                    #figure(id: \"q\" + str(1))[B]\n\n#figure[C] <c>\n";
        let scripted = world_of(&[("main.fol", main)]);
        let at = main.find("@fig:z").unwrap() + 1;
        assert_eq!(
            rename(&scripted, "main.fol", at, "fig:y"),
            Err(RenameError::Computed("fig:z".into()))
        );
        let at = main.find("<c>").unwrap() + 1;
        assert_eq!(
            rename(&scripted, "main.fol", at, "q1"),
            Err(RenameError::InUse("q1".into(), None))
        );
        assert!(rename(&scripted, "main.fol", at, "q2").is_ok());
        // A label a script gives in one version of a shuffled paper only.
        let manifest = "[project]\nentry = \"main.fol\"\nedition = \"2027\"\n\
                        compiler = \"0.0.0\"\nversions = [\"A\", \"B\"]\n";
        let mut versioned = World::builder().build(manifest, None).unwrap();
        let main = "#figure(id: \"q\" + version)[A]\n\n#figure[C] <c>\n";
        versioned.set_source("main.fol", main).unwrap();
        let at = main.find("<c>").unwrap() + 1;
        assert_eq!(
            rename(&versioned, "main.fol", at, "qB"),
            Err(RenameError::InUse("qB".into(), None))
        );
        // A construct that failed to evaluate may have given labels.
        let broken = world_of(&[("main.fol", "#figure[A] <a>\n\n#nope()\n")]);
        assert_eq!(
            rename(&broken, "main.fol", 12, "b"),
            Err(RenameError::Unevaluated)
        );
        // LaTeX math's labels are definitions; not those in a comment or
        // after a line break.
        let main = "$:tex a % \\label{eq:c}\n b \\\\label{eq:d} \\label{eq:b}$\n";
        let tex = world_of(&[("main.fol", main)]);
        assert!(occurrences(&tex, "eq:c").is_empty());
        assert!(occurrences(&tex, "eq:d").is_empty());
        assert_eq!(occurrences(&tex, "eq:b").len(), 1);
        // A label written in one variant and made by a script in another
        // is not renamed: the other's element would keep it.
        let manifest = "[project]\nentry = \"main.fol\"\nedition = \"2027\"\n\
                        compiler = \"0.0.0\"\n\n[variants.exam]\ntargets = [\"pdf\"]\n\n\
                        [variants.markscheme]\ntargets = [\"pdf\"]\n";
        let mut mixed = World::builder().build(manifest, None).unwrap();
        let main = "#in-variant(\"exam\")[#figure[A] <q1>]\n\n\
                    #in-variant(\"markscheme\")[#figure(id: \"q\" + str(1))[B]]\n\nSee @q1.\n";
        mixed.set_source("main.fol", main).unwrap();
        let at = main.find("@q1").unwrap() + 1;
        assert_eq!(
            rename(&mixed, "main.fol", at, "q:one"),
            Err(RenameError::Computed("q1".into()))
        );
        // LaTeX math's labels are definitions.
        let main = "$:tex E = m c^2 \\label{eq:e} $\n\nSee @eq:e.\n";
        let tex = world_of(&[("main.fol", main)]);
        let at = main.find("eq:e").unwrap() + 1;
        assert_eq!(label_at(&tex, "main.fol", at).unwrap().0, "eq:e");
        let at = main.find("@eq:e").unwrap() + 1;
        let renamed = rename(&tex, "main.fol", at, "eq:energy").unwrap();
        assert_eq!(
            renamed.files[0].1.apply(main),
            "$:tex E = m c^2 \\label{eq:energy} $\n\nSee @eq:energy.\n"
        );
        // The cursor just after the name names it.
        assert_eq!(label_at(&world, "main.fol", 14).unwrap().0, "a");
    }
}
