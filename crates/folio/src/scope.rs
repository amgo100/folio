//! Which binding a name stands for at a place in a content file, read from
//! the sources: a variable is bound from where its `#let`, `#element` or
//! `#import` ends to the end of the block it stands in (SPEC §4.3), so a
//! call an editor writes or moves names the same thing only where the same
//! binding holds.

use std::collections::HashSet;

use folio_core::project::ProjectPath;
use folio_syntax::ast;
use folio_syntax::{LinkedNode, Source, SyntaxKind};

use crate::World;

/// The binding a name stands for at a place.
#[derive(Debug, Copy, Clone, PartialEq, Eq)]
pub(crate) struct Binding {
    /// Where the binding ends in the file: the name holds from there.
    pub end: usize,
    /// Whether it is an element's declaration (`#element`), or the import
    /// of one under its own or another name.
    pub element: bool,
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
    seen: &mut HashSet<String>,
) -> Option<Binding> {
    let path = crate::diag::Files::path(world, source.id())?;
    let mut last = None;
    walk(&LinkedNode::new(source.root()), at, &mut |node| {
        if let Some(element) = binds(world, &path, node, name, seen) {
            last = Some(Binding {
                end: node.range().end,
                element,
            });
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

/// Whether a `#let`, `#element` or `#import` of the file at `path` binds
/// `name`, and if so whether to an element's declaration.
fn binds(
    world: &World,
    path: &str,
    node: &LinkedNode<'_>,
    name: &str,
    seen: &mut HashSet<String>,
) -> Option<bool> {
    if let Some(decl) = node.cast::<ast::ElementDecl<'_>>() {
        return (decl.name().get() == name).then_some(true);
    }
    if let Some(binding) = node.cast::<ast::LetBinding<'_>>() {
        let named = binding.kind().bindings().iter().any(|i| i.get() == name);
        return named.then_some(false);
    }
    let import = node.cast::<ast::ModuleImport<'_>>()?;
    let listed = match import.imports() {
        Some(ast::Imports::Items(items)) => {
            let item = items.iter().find(|i| i.bound_name().get() == name);
            item.map(|item| {
                item.path().iter().count() == 1
                    && exported(world, path, import, item.original_name().get(), seen)
                        .flatten()
                        .is_some_and(|b| b.element)
            })
        }
        Some(ast::Imports::Wildcard) => match exported(world, path, import, name, seen) {
            Some(found) => found.map(|b| b.element),
            // A module that is not a file of the project may hold any name.
            None => Some(false),
        },
        None => None,
    };
    listed.or_else(|| {
        let module = match import.new_name() {
            Some(renamed) => renamed.get() == name,
            None => import.imports().is_none() && import.bare_name().is_ok_and(|n| n == name),
        };
        module.then_some(false)
    })
}

/// What `name` is bound to at the end of the file an import reads: `None`
/// where that is not a content file of the project, `Some(None)` where the
/// file binds no such name.
fn exported(
    world: &World,
    path: &str,
    import: ast::ModuleImport<'_>,
    name: &str,
    seen: &mut HashSet<String>,
) -> Option<Option<Binding>> {
    let ast::Expr::Str(text) = import.source() else {
        return None;
    };
    let text = text.get();
    if text.starts_with('@') {
        return None;
    }
    let target = ProjectPath::new(path)?.join(text.as_str())?;
    let source = world.source(target.as_str())?;
    // Files that import each other bind nothing through the circle.
    if !seen.insert(target.as_str().to_owned()) {
        return Some(None);
    }
    let found = binding_in(world, &source, source.text().len(), name, seen);
    seen.remove(target.as_str());
    Some(found)
}

#[cfg(test)]
mod tests {
    use super::binding;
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
            .map(|(i, (at, _))| binding(&world, &source, at - i, "hint").map(|b| b.element))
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
    }
}
