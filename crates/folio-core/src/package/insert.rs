//! A package's insert-menu entries (SPEC §3.2, §3.4, #1562): each entry's
//! `call`, written as markup in the manifest, read into the
//! [`InsertCall`] a native component builds, once the package's elements
//! are known.
//!
//! The call is one call of one of the package's elements, by its own
//! name, with named fields and at most one body: `#callout(level: 2)[..]`.
//! In its body, a call of another of the package's elements is a call of
//! the entry, read the same way, and everything else is markup, kept as
//! written between those calls.

use ecow::{EcoString, EcoVec, eco_format};
use folio_component::{ElementSchema, InsertCall, InsertEntry, InsertPiece, Name};
use folio_syntax::ast::{self, AstNode};
use folio_syntax::{DiagSpan, SyntaxKind, SyntaxNode};

use crate::db::Db;
use crate::diag::{self, Diagnostic};
use crate::project::{ComponentName, PackageManifest};

/// The package's insert-menu entries, or `None` after reporting an entry
/// whose call cannot be read.
pub(super) fn entries(
    db: &dyn Db,
    name: &ComponentName,
    manifest: &PackageManifest,
    elements: &[ElementSchema],
) -> Option<EcoVec<InsertEntry>> {
    let mut out = EcoVec::new();
    let mut ok = true;
    for entry in &manifest.insert {
        match read_call(&entry.call.v, elements) {
            Ok(call) => out.push(InsertEntry::new(
                entry.name.v.clone(),
                entry.label.v.clone(),
                call,
            )),
            Err((message, hint)) => {
                diag::report(
                    db,
                    Diagnostic::error(
                        entry.call.span,
                        eco_format!(
                            "package `{name}`: the insert entry `{}` {message}",
                            entry.name.v
                        ),
                    )
                    .with_hint(hint),
                );
                ok = false;
            }
        }
    }
    ok.then_some(out)
}

/// Where in the manifest an error of the registry's about the package's
/// affordances or insert entries is: at the table of the element or the
/// entry it names (SPEC §3.4).
pub(super) fn error_span(manifest: &PackageManifest, message: &str) -> Option<DiagSpan> {
    let entry = manifest
        .insert
        .iter()
        .find(|entry| message.starts_with(&*eco_format!("the insert entry `{}` ", entry.name.v)));
    if let Some(entry) = entry {
        return Some(entry.name.span);
    }
    manifest.affordances.iter().find_map(|decl| {
        let element = &decl.v.element;
        [
            eco_format!("the affordances of `{element}` "),
            eco_format!("affordances are declared for `{element}`,"),
            eco_format!("a handle of `{element}` "),
            eco_format!("the snapping grid of `{element}` "),
        ]
        .iter()
        .any(|prefix| message.starts_with(prefix.as_str()))
        .then_some(decl.span)
    })
}

/// Why a call cannot be read, and a hint.
type Unread = (EcoString, EcoString);

const SHAPE: &str = "write one call of one of the package's elements, with named fields and a \
                     body in brackets: `#callout(title: [Note])[Text.]`";

/// Reads the markup of an entry's call.
fn read_call(text: &str, elements: &[ElementSchema]) -> Result<InsertCall, Unread> {
    let root = folio_syntax::parse(text);
    let (errors, _) = root.errors_and_warnings();
    if let Some(error) = errors.first() {
        return Err((
            eco_format!("has a syntax error in its call: {}", error.message),
            SHAPE.into(),
        ));
    }
    let mut calls = Vec::new();
    let mut children = root.children().peekable();
    while let Some(child) = children.next() {
        match child.kind() {
            SyntaxKind::Hash
                if children
                    .peek()
                    .is_some_and(|n| n.kind() == SyntaxKind::FuncCall) =>
            {
                calls.push(children.next().expect("peeked"));
            }
            kind if kind.is_trivia() || kind == SyntaxKind::Space => {}
            _ => {
                return Err((
                    "writes more than one call".into(),
                    "write one call; the calls it holds go in its body".into(),
                ));
            }
        }
    }
    let [call] = calls.as_slice() else {
        return Err(("writes more than one call".into(), SHAPE.into()));
    };
    let call = call
        .cast::<ast::FuncCall<'_>>()
        .ok_or_else(|| ("is not a call".into(), SHAPE.into()))?;
    let element = element_of(call, elements).ok_or_else(|| {
        (
            eco_format!(
                "calls `{}`, which is not an element of the package",
                call.callee().to_untyped().full_text()
            ),
            EcoString::from(
                "an entry calls one of the package's elements, by its own name, without a \
                 namespace",
            ),
        )
    })?;
    read_element_call(call, element, elements)
}

/// The package's element a call calls by its own name.
fn element_of<'e>(call: ast::FuncCall<'_>, elements: &'e [ElementSchema]) -> Option<&'e Name> {
    let ast::Expr::Ident(ident) = call.callee() else {
        return None;
    };
    elements
        .iter()
        .map(|e| &e.name)
        .find(|n| n.as_str() == ident.as_str())
}

/// Reads a call of the element `element`: its named fields and its body.
fn read_element_call(
    call: ast::FuncCall<'_>,
    element: &Name,
    elements: &[ElementSchema],
) -> Result<InsertCall, Unread> {
    let mut out = InsertCall::new(element.clone());
    let mut body: Option<&SyntaxNode> = None;
    for arg in call.args().items() {
        match arg {
            ast::Arg::Named(named) => {
                let field = Name::new(named.name().as_str()).ok_or_else(|| {
                    (
                        eco_format!("gives `{element}` a field that is not a name"),
                        SHAPE.into(),
                    )
                })?;
                out = out.field(field, named.expr().to_untyped().full_text());
            }
            ast::Arg::Pos(ast::Expr::ContentBlock(block)) if body.is_none() => {
                body = Some(block.body().to_untyped());
            }
            ast::Arg::Pos(ast::Expr::ContentBlock(_)) => {
                return Err((
                    eco_format!("gives `{element}` more than one body"),
                    SHAPE.into(),
                ));
            }
            _ => {
                return Err((
                    eco_format!("gives `{element}` a value without a field's name"),
                    "name each field: `title: [Note]`; the body goes in brackets".into(),
                ));
            }
        }
    }
    if let Some(body) = body {
        out = out.empty_body();
        for piece in pieces(body, elements)? {
            out = out.piece(piece);
        }
    }
    Ok(out)
}

/// The pieces of a body: the calls of the package's elements in it that
/// stand apart, with a space or the body's edge on each side, and the
/// markup between them, trimmed, where it holds any. An entry writes each
/// piece on a line of its own, where a line break reads as the space it
/// stands for; a call joined to the text beside it, as in `(#keyword[x])`,
/// stays in its markup, so the body reads as written.
fn pieces(body: &SyntaxNode, elements: &[ElementSchema]) -> Result<Vec<InsertPiece>, Unread> {
    let mut out = Vec::new();
    let mut markup = EcoString::new();
    let flush = |markup: &mut EcoString, out: &mut Vec<InsertPiece>| {
        let text = markup.trim();
        if !text.is_empty() {
            out.push(InsertPiece::Markup(text.into()));
        }
        markup.clear();
    };
    let children: Vec<&SyntaxNode> = body.children().collect();
    let apart = |node: Option<&&SyntaxNode>| {
        node.is_none_or(|n| matches!(n.kind(), SyntaxKind::Space | SyntaxKind::Parbreak))
    };
    let mut i = 0;
    while i < children.len() {
        let child = children[i];
        if child.kind() == SyntaxKind::Hash
            && let Some(next) = children.get(i + 1)
            && let Some(call) = next.cast::<ast::FuncCall<'_>>()
            && let Some(element) = element_of(call, elements)
            && apart(i.checked_sub(1).and_then(|j| children.get(j)))
            && apart(children.get(i + 2))
        {
            flush(&mut markup, &mut out);
            out.push(InsertPiece::Call(read_element_call(
                call, element, elements,
            )?));
            i += 2;
            continue;
        }
        markup.push_str(&child.full_text());
        i += 1;
    }
    flush(&mut markup, &mut out);
    Ok(out)
}

#[cfg(test)]
mod tests {
    use folio_component::ElementKind;

    use super::*;

    fn n(s: &str) -> Name {
        Name::new(s).unwrap()
    }

    fn elements() -> Vec<ElementSchema> {
        ["callout", "note"]
            .into_iter()
            .map(|name| ElementSchema::new(n(name), ElementKind::Block))
            .collect()
    }

    fn markup(call: &InsertCall) -> EcoString {
        call.markup(&|n| n.as_str().into(), "")
    }

    #[test]
    fn calls_are_read_with_their_fields_and_bodies() {
        let call = read_call(
            "#callout(level: 2, title: [Units])[Some *text*. #note[] More.]",
            &elements(),
        )
        .unwrap();
        assert_eq!(call.element, n("callout"));
        assert_eq!(
            call.fields.as_slice(),
            [(n("level"), "2".into()), (n("title"), "[Units]".into())]
        );
        assert_eq!(
            markup(&call),
            "#callout(level: 2, title: [Units])[\n  Some *text*.\n  #note[]\n  More.\n]"
        );
        let plain = read_call("  #note[Just text.]\n", &elements()).unwrap();
        assert_eq!(markup(&plain), "#note[Just text.]");
        // A call joined to the text beside it stays in its markup.
        let joined = read_call("#note[See (#callout[x]), then #callout[y].]", &elements()).unwrap();
        assert_eq!(
            markup(&joined),
            "#note[See (#callout[x]), then #callout[y].]"
        );
        // A call of something else in a body is markup.
        let other = read_call("#note[#emph[a] b]", &elements()).unwrap();
        assert_eq!(markup(&other), "#note[#emph[a] b]");
        assert_eq!(
            markup(&read_call("#note()", &elements()).unwrap()),
            "#note()"
        );
    }

    #[test]
    fn other_markup_is_refused() {
        let refused = |text: &str| read_call(text, &elements()).unwrap_err().0;
        assert_eq!(refused("Text."), "writes more than one call");
        assert_eq!(refused("#note[] #note[]"), "writes more than one call");
        assert_eq!(
            refused("#emph[a]"),
            "calls `emph`, which is not an element of the package"
        );
        assert_eq!(
            refused("#house.note[a]"),
            "calls `house.note`, which is not an element of the package"
        );
        assert_eq!(
            refused("#note(1)[a]"),
            "gives `note` a value without a field's name"
        );
        assert_eq!(refused("#note[a][b]"), "gives `note` more than one body");
        assert!(refused("#note(").starts_with("has a syntax error in its call"));
    }
}
