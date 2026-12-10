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
//! name the project already uses in any of these places: it would join the
//! renamed element to another's references or rules, or make a reference
//! or a rule that names nothing start to resolve (D-1154-1).

use std::fmt::{self, Display, Formatter};
use std::ops::Range;

use ecow::EcoString;
use folio_syntax::ast;
use folio_syntax::fmt::Edits;
use folio_syntax::{LinkedNode, Side, SyntaxKind, is_valid_label_literal_id};

use crate::World;

/// How a label is written where it occurs.
#[derive(Debug, Copy, Clone, Eq, PartialEq, Hash)]
#[non_exhaustive]
pub enum OccurrenceKind {
    /// A label in content: `<fig:ball>`, after an element, as a value or
    /// in a formula.
    Label,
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
            match selector.and_then(|s| s.children().find(|c| c.kind() == SyntaxKind::LabelName)) {
                Some(name) => written(&name),
                None => written(&leaf),
            }
        })
        .map(|(name, range, _)| (name, range))
}

/// Every place in the world's sources where `label` is written, by path
/// and position.
pub fn occurrences(world: &World, label: &str) -> Vec<Occurrence> {
    let mut found = Vec::new();
    for path in world.source_paths() {
        let Some(source) = world.source(path.as_str()) else {
            continue;
        };
        let path = EcoString::from(path.as_str());
        visit(&LinkedNode::new(source.root()), &mut |node| {
            if let Some((name, range, kind)) = written(node)
                && name == label
            {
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
    /// The project already uses the new name, at the first of these places.
    InUse(EcoString, Occurrence),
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
            Self::InUse(name, at) => write!(
                f,
                "the label `{name}` is already used in {}: choose a name the project does not use",
                at.path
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
        if let Some(at) = occurrences(world, to).into_iter().next() {
            return Err(RenameError::InUse(to.into(), at));
        }
        for occurrence in occurrences(world, from) {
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

/// Calls `f` on `node` and everything inside it, in order.
fn visit(node: &LinkedNode<'_>, f: &mut impl FnMut(&LinkedNode<'_>)) {
    f(node);
    for child in node.children() {
        visit(&child, f);
    }
}

/// The label a node writes, the bytes of its name and how it is written:
/// a label, reference or label name leaf, or the string of an `id` field.
fn written(node: &LinkedNode<'_>) -> Option<(EcoString, Range<usize>, OccurrenceKind)> {
    let range = node.range();
    match node.kind() {
        SyntaxKind::Label if !is_citation_key(node) => {
            let name = node.get().cast::<ast::Label<'_>>()?.get();
            let start = range.start + 1;
            Some((
                name.into(),
                start..start + name.len(),
                OccurrenceKind::Label,
            ))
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

/// Whether a label is the key of a citation, `#cite(<key>)` or
/// `#cite(key: <key>)`, which names an entry of a bibliography.
fn is_citation_key(label: &LinkedNode<'_>) -> bool {
    let mut parent = label.parent();
    if let Some(named) = parent.filter(|p| p.kind() == SyntaxKind::Named) {
        let is_key = named
            .cast::<ast::Named<'_>>()
            .is_some_and(|n| n.name().get() == "key");
        if !is_key {
            return false;
        }
        parent = named.parent();
    }
    let Some(args) = parent.filter(|p| p.kind() == SyntaxKind::Args) else {
        return false;
    };
    args.parent()
        .and_then(|call| call.cast::<ast::FuncCall<'_>>())
        .is_some_and(|call| matches!(call.callee(), ast::Expr::Ident(i) if i.get() == "cite"))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn world(sources: &[(&str, &str)]) -> World {
        let manifest =
            "[project]\nentry = \"main.fol\"\nedition = \"2027\"\ncompiler = \"0.0.0\"\n";
        let mut world = World::builder().build(manifest, None).unwrap();
        for (path, text) in sources {
            world.set_source(path, *text).unwrap();
        }
        world
    }

    #[test]
    fn every_form_is_found_and_renamed() {
        let main = "#figure[A] <fig:a>\n\nSee @fig:a[Fig.] on #ref(<fig:a>, form: \"page\").\n\n\
                    #figure(id: \"fig:a2\")[B]\n\n#cite(<fig:a>)\n";
        let sheet = "#{fig:a} { width: 40%; }\n";
        let world = world(&[("main.fol", main), ("styles/overrides.fsty", sheet)]);
        let found = occurrences(&world, "fig:a");
        let kinds: Vec<_> = found.iter().map(|o| (o.path.as_str(), o.kind)).collect();
        assert_eq!(
            kinds,
            [
                ("main.fol", OccurrenceKind::Label),
                ("main.fol", OccurrenceKind::Reference),
                ("main.fol", OccurrenceKind::Label),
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
        let world = world(&[("main.fol", main)]);
        assert!(matches!(
            rename(&world, "main.fol", 13, "b"),
            Err(RenameError::InUse(..))
        ));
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
        // The cursor just after the name names it.
        assert_eq!(label_at(&world, "main.fol", 14).unwrap().0, "a");
    }
}
