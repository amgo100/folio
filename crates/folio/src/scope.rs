//! Which binding a name stands for at a place in a content file, read from
//! the sources: a variable is bound from where its `#let`, `#element` or
//! `#import` ends to the end of the block it stands in (SPEC §4.3), so a
//! call an editor writes or moves names the same thing only where the same
//! binding holds.

use std::collections::HashSet;

use ecow::EcoString;
use folio_core::project::ProjectPath;
use folio_syntax::ast;
use folio_syntax::{LinkedNode, Source, SyntaxKind};

use crate::World;

/// What a name stands for at a place, the same however many imports lead
/// there. Paths are project paths of content files.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum Binding {
    /// The element a file declares by a name (`#element`).
    Element { path: EcoString, name: EcoString },
    /// A file imported as a module.
    Module(EcoString),
    /// Any other binding, by the file it is in and where it ends there: a
    /// `#let`, or an import that cannot be followed, as a package's.
    Other { path: EcoString, end: usize },
}

/// The binding of `name` at byte `at` of `source`: the last before it whose
/// block is still open there. `None` where the file binds no such name, as
/// for a built-in or a component's element.
pub(crate) fn binding(world: &World, source: &Source, at: usize, name: &str) -> Option<Binding> {
    binding_in(world, source, at, name, &mut HashSet::new())
}

fn binding_in(
    world: &World,
    source: &Source,
    at: usize,
    name: &str,
    seen: &mut HashSet<EcoString>,
) -> Option<Binding> {
    let path = crate::diag::Files::path(world, source.id())?;
    let mut last = None;
    walk(&LinkedNode::new(source.root()), at, &mut |node| {
        if let Some(found) = binds(world, source, &path, node, name, seen) {
            last = Some(found);
        }
    });
    last
}

/// Visits the bindings that end by `at` in the blocks open there, in order.
fn walk(node: &LinkedNode<'_>, at: usize, visit: &mut impl FnMut(&LinkedNode<'_>)) {
    let range = node.range();
    if range.start >= at {
        return;
    }
    match node.kind() {
        SyntaxKind::LetBinding | SyntaxKind::ElementDecl | SyntaxKind::ModuleImport
            if range.end <= at =>
        {
            visit(node);
            return;
        }
        // Nothing a closed block binds is seen after it.
        SyntaxKind::ContentBlock | SyntaxKind::CodeBlock | SyntaxKind::Closure
            if range.end <= at =>
        {
            return;
        }
        _ => {}
    }
    for child in node.children() {
        walk(&child, at, visit);
    }
}

/// What a `#let`, `#element` or `#import` of `source`, the file at `path`,
/// binds `name` to, if it does.
fn binds(
    world: &World,
    source: &Source,
    path: &EcoString,
    node: &LinkedNode<'_>,
    name: &str,
    seen: &mut HashSet<EcoString>,
) -> Option<Binding> {
    let other = || Binding::Other {
        path: path.clone(),
        end: node.range().end,
    };
    if let Some(decl) = node.cast::<ast::ElementDecl<'_>>() {
        return (decl.name().get() == name).then(|| Binding::Element {
            path: path.clone(),
            name: name.into(),
        });
    }
    if let Some(binding) = node.cast::<ast::LetBinding<'_>>() {
        let named = binding.kind().bindings().iter().any(|i| i.get() == name);
        return named.then(other);
    }
    let import = node.cast::<ast::ModuleImport<'_>>()?;
    let module = match import.new_name() {
        Some(renamed) => renamed.get() == name,
        None => import.imports().is_none() && import.bare_name().is_ok_and(|n| n == name),
    };
    // The file it reads, where that is one of the project's.
    let file = |seen: &mut HashSet<EcoString>| match import.source() {
        ast::Expr::Str(text) if !text.get().starts_with('@') => {
            let target = ProjectPath::new(path)?.join(text.get().as_str())?;
            Some(EcoString::from(target.as_str()))
        }
        ast::Expr::Ident(ident) => {
            match binding_in(world, source, node.range().start, ident.get(), seen)? {
                Binding::Module(path) => Some(path),
                _ => None,
            }
        }
        _ => None,
    };
    let listed = match import.imports() {
        Some(ast::Imports::Items(items)) => items
            .iter()
            .find(|i| i.bound_name().get() == name)
            .map(|item| {
                (item.path().iter().count() == 1)
                    .then(|| file(seen))
                    .flatten()
                    .and_then(|file| exported(world, &file, item.original_name().get(), seen))
                    .flatten()
                    .unwrap_or_else(other)
            }),
        // A module that is not a file of the project, as `calc` or a
        // package's, is taken to hold no such name.
        Some(ast::Imports::Wildcard) => file(seen)
            .and_then(|file| exported(world, &file, name, seen))
            .flatten(),
        None => None,
    };
    listed.or_else(|| module.then(|| file(seen).map_or_else(other, Binding::Module)))
}

/// What `name` is bound to at the end of the content file at `path`:
/// `None` where the project has no such file, `Some(None)` where the file
/// binds no such name.
fn exported(
    world: &World,
    path: &EcoString,
    name: &str,
    seen: &mut HashSet<EcoString>,
) -> Option<Option<Binding>> {
    let source = world.source(path)?;
    // Files that import each other bind nothing through the circle.
    if !seen.insert(path.clone()) {
        return Some(None);
    }
    let found = binding_in(world, &source, source.text().len(), name, seen);
    seen.remove(path);
    Some(found)
}

#[cfg(test)]
mod tests {
    use super::{Binding, binding};
    use crate::World;

    const MANIFEST: &str =
        "[project]\nentry = \"main.fol\"\nedition = \"2027\"\ncompiler = \"0.0.0\"\n";

    /// Whether `hint` is bound at each `^` of `main`, and to an element.
    fn at_marks(main: &str) -> Vec<Option<bool>> {
        let mut world = World::new(MANIFEST).unwrap();
        world
            .set_source(
                "notes.fol",
                "#element hint() { kind: note }\n#let other = 1\n",
            )
            .unwrap();
        world
            .set_source(
                "again.fol",
                "#import \"notes.fol\": *\n#import \"main.fol\": *\n",
            )
            .unwrap();
        world
            .set_source("main.fol", &main.replace('^', ""))
            .unwrap();
        let source = world.source("main.fol").unwrap();
        main.match_indices('^')
            .enumerate()
            .map(|(i, (at, _))| {
                binding(&world, &source, at - i, "hint")
                    .map(|b| matches!(b, Binding::Element { name, .. } if name == "hint"))
            })
            .collect()
    }

    #[test]
    fn a_name_is_bound_after_its_binding_and_within_its_block() {
        let element = Some(true);
        let marks = at_marks("One^\n\n#element hint() { kind: note }\n\nTwo^ #strong[in^]\n");
        assert_eq!(marks, [None, element, element]);
        let marks = at_marks("#strong[#let hint = 1\n in^] out^\n\n= Head #let hint = 1\n\nTwo^\n");
        assert_eq!(marks, [Some(false), None, Some(false)]);
    }

    #[test]
    fn an_import_binds_what_its_file_declares() {
        let element = Some(true);
        assert_eq!(
            at_marks("One^\n\n#import \"notes.fol\": hint\n\nTwo^\n"),
            [None, element]
        );
        assert_eq!(at_marks("#import \"notes.fol\": *\n\nOne^\n"), [element]);
        // Through another file, which imports this one back.
        assert_eq!(at_marks("#import \"again.fol\": *\n\nOne^\n"), [element]);
        assert_eq!(at_marks("#import \"notes.fol\"\n\nOne^\n"), [None]);
        assert_eq!(
            at_marks("#import \"notes.fol\": hint as h\n\nOne^\n"),
            [None]
        );
        assert_eq!(
            at_marks("#import \"notes.fol\": other as hint\n\nOne^\n"),
            [Some(false)]
        );
        // By the module's name, and an element of another name.
        assert_eq!(at_marks("#import calc: *\n\nOne^\n"), [None]);
        let module = "#import \"notes.fol\"\n\nOne^\n\n#import notes: *\n\nTwo^\n";
        assert_eq!(at_marks(module), [None, element]);
        assert_eq!(
            at_marks(
                "#element tip() { kind: block }\n\n#import \"main.fol\": tip as hint\n\nOne^\n"
            ),
            [Some(false)]
        );
    }

    #[test]
    fn imports_of_one_declaration_are_one_binding() {
        let mut world = World::new(MANIFEST).unwrap();
        world
            .set_source("notes.fol", "#element hint() { kind: note }\n")
            .unwrap();
        let main = "#import \"notes.fol\": hint\n\nOne\n\n#import \"notes.fol\"\n\n#import notes: *\n\nTwo\n";
        world.set_source("main.fol", main).unwrap();
        let source = world.source("main.fol").unwrap();
        let at = |word: &str, name: &str| binding(&world, &source, main.find(word).unwrap(), name);
        assert!(at("One", "hint").is_some());
        assert_eq!(at("One", "hint"), at("Two", "hint"));
        assert_eq!(at("Two", "sidenote"), None);
    }
}
