//! Completion (SPEC §12.3): what may be written at a place in a source.
//!
//! In content:
//! - after `#`, the names of the elements a call can make: the built-in
//!   ones, the project's own, and those of components and packages, each
//!   qualified (`house.callout`) and, where the name resolves to it, as the
//!   lockfile binds it, unqualified (`callout`);
//! - inside an element's call, where an argument starts, the names of the
//!   fields not yet given, the element's own and the universal ones;
//! - after `@`, the labels the project writes for its elements;
//! - the project's switches after `switch.`, and variants and switches'
//!   values in the strings of `#in-variant` and of comparisons (SPEC §6.1).
//!
//! In a stylesheet:
//! - where a selector stands (outside a rule's block, or in an `@variant`
//!   or `@target` block), element names as above, the names of parts
//!   (slots and content fields) and `page`; after `#{`, labels; after a
//!   `:`, the pseudo-classes that may stand on the element before it, the
//!   states its component declares among them;
//! - in an `@variant` scope, here and in a scoped rule: variants,
//!   switches and their values;
//! - inside a rule's block, before a `:`, the properties the build knows,
//!   a component's qualified and, as the lockfile binds it, unqualified;
//! - in a slide layout, `align-areas` and, after its `:`, its keywords;
//! - after a property's `:`, the keywords its type takes and the tokens
//!   the project's stylesheets define (`$accent`).
//!
//! Where a place is found is read from the text before it, so that what
//! is half typed and does not parse yet still completes.

use std::collections::BTreeMap;
use std::ops::Range;

use ecow::{EcoString, eco_format};
use folio_component::{Body, FieldType, PropertyType, QualifiedName, UNIVERSAL_FIELDS};
use folio_core::pipeline::slides::{ALIGN_AREAS, ALIGN_AREAS_VALUES};
use folio_syntax::{LinkedNode, Side, SyntaxKind, ast};

use crate::World;

/// What a completion offers.
#[derive(Debug, Copy, Clone, Eq, PartialEq, Hash)]
#[non_exhaustive]
pub enum ItemKind {
    /// An element's name.
    Element,
    /// A field of an element's call.
    Field,
    /// A label.
    Label,
    /// A part's name in a selector: a slot or content field.
    Part,
    /// A property's name.
    Property,
    /// A keyword value of a property.
    Keyword,
    /// A token: `$accent`.
    Token,
}

/// One thing a completion offers.
#[derive(Debug, Clone, Eq, PartialEq, Hash)]
pub struct Item {
    /// What the list shows and filters by: `callout`, `caption`,
    /// `fig:ball`, `$accent`.
    pub label: EcoString,
    /// What it is.
    pub kind: ItemKind,
    /// A short description: the component an element comes from, a
    /// field's type, a label's file and line.
    pub detail: EcoString,
    /// The text that replaces [`Completion::range`]: the label, followed by
    /// `: ` for a field or property.
    pub insert: EcoString,
}

/// What may be written at a place, and the bytes it replaces: the part of
/// a name typed already.
#[derive(Debug, Clone, Eq, PartialEq, Hash)]
pub struct Completion {
    /// The bytes an item replaces.
    pub range: Range<usize>,
    /// What may be written, in the order offered.
    pub items: Vec<Item>,
}

/// What may be written at a byte of a source: `None` where nothing is
/// completed there.
pub fn complete(world: &World, path: &str, byte: usize) -> Option<Completion> {
    // A query that panics completes nothing, as the long-lived world of an
    // editor keeps running.
    crate::stage(world, || complete_at(world, path, byte))
        .ok()
        .flatten()
}

/// [`complete`], unguarded.
fn complete_at(world: &World, path: &str, byte: usize) -> Option<Completion> {
    let source = world.source(path)?;
    let text = source.text();
    if byte > text.len() || !text.is_char_boundary(byte) {
        return None;
    }
    let before = &text[..byte];
    // The name typed so far: letters, digits, `-`, `_`, `:` and `.`.
    let start = before
        .char_indices()
        .rev()
        .take_while(|(_, c)| c.is_alphanumeric() || matches!(c, '-' | '_' | ':' | '.'))
        .last()
        .map_or(byte, |(i, _)| i);
    // In a stylesheet, `:` is part of a name only in a label (`#{fig:ball}`);
    // elsewhere it ends a property or starts a pseudo-class.
    let start = if path.ends_with(".fsty") && !before[..start].ends_with("#{") {
        before[start..].rfind(':').map_or(start, |i| start + i + 1)
    } else {
        start
    };
    let typed = &before[start..];
    let lead = &before[..start];
    let items = if path.ends_with(".fsty") {
        if in_comment(&source, byte) {
            return None;
        }
        stylesheet(world, lead, typed)
    } else {
        content(world, &source, lead, typed, byte)
    }?;
    let range = match items.first() {
        // A token's `$` is part of what it replaces.
        Some(item) if item.kind == ItemKind::Token && lead.ends_with('$') => start - 1..byte,
        _ => start..byte,
    };
    Some(Completion { range, items })
}

/// Completion in content.
fn content(
    world: &World,
    source: &folio_syntax::Source,
    lead: &str,
    typed: &str,
    byte: usize,
) -> Option<Vec<Item>> {
    // Not in a string, raw text or a link (`page#`).
    let root = LinkedNode::new(source.root());
    let quoted = root.leaf_at(byte, Side::Before).is_some_and(|leaf| {
        matches!(leaf.kind(), SyntaxKind::Str | SyntaxKind::Link)
            || leaf.parent().is_some_and(|p| p.kind() == SyntaxKind::Raw)
    });
    if quoted {
        let leaf = root.leaf_at(byte, Side::Before)?;
        return named_in_string(world, &leaf, typed, byte)
            .or_else(|| scope(world, lead, typed, true));
    }
    if let Some(items) = scope(world, lead, typed, true) {
        return Some(items);
    }
    // A switch a script reads: `switch.audience`.
    if typed.starts_with("switch.")
        && root
            .leaf_at(byte, Side::Before)
            .is_some_and(|leaf| leaf.kind() != SyntaxKind::Text)
    {
        return Some(switches(world, "switch.", "", typed));
    }
    if lead.ends_with('@') {
        return Some(labels(world, typed));
    }
    // A `#` not escaped by a backslash, which an escaped one may stand
    // before (`\\#`).
    let hash = lead.strip_suffix('#');
    let escapes = hash.map_or(0, |rest| rest.len() - rest.trim_end_matches('\\').len());
    if hash.is_some() && escapes.is_multiple_of(2) {
        return Some(elements(world, typed, true));
    }
    // Where an argument of an element's call starts.
    // The name typed, or else the `(` or `,` before the spaces typed: an
    // unclosed call's arguments may not hold the spaces after them.
    let anchor = if typed.is_empty() {
        lead.trim_end().len()
    } else {
        byte
    };
    let leaf = root.leaf_at(anchor, Side::Before)?;
    let mut node = leaf.parent().cloned();
    while let Some(current) = node {
        match current.kind() {
            SyntaxKind::Args => {
                let opens = lead.trim_end().ends_with(['(', ',']);
                if !opens || typed.contains([':', '.']) {
                    return None;
                }
                return fields(world, &current, typed);
            }
            // Inside content or a value, no field starts.
            SyntaxKind::ContentBlock
            | SyntaxKind::Markup
            | SyntaxKind::Named
            | SyntaxKind::Array
            | SyntaxKind::Dict
            | SyntaxKind::CodeBlock => return None,
            _ => node = current.parent().cloned(),
        }
    }
    None
}

/// The project's switches whose names start with `typed`, each between
/// `before` and `after`.
fn switches(world: &World, before: &str, after: &str, typed: &str) -> Vec<Item> {
    let names = world.manifest().switches.iter().map(|s| s.name.v.as_str());
    names
        .map(|name| (name, eco_format!("{before}{name}")))
        .filter(|(_, label)| label.starts_with(typed))
        .map(|(name, label)| Item {
            insert: eco_format!("{label}{after}"),
            label,
            kind: ItemKind::Field,
            detail: eco_format!(
                "a switch: {}",
                crate::switches::values(world, name).join(", ")
            ),
        })
        .collect()
}

/// The project's variants whose names start with `typed`.
fn variants(world: &World, typed: &str) -> Vec<Item> {
    let names = world.manifest().variants.iter().map(|v| v.name.v.as_str());
    names
        .filter(|name| name.starts_with(typed))
        .map(|name| Item {
            label: name.into(),
            insert: name.into(),
            kind: ItemKind::Keyword,
            detail: "a variant".into(),
        })
        .collect()
}

/// The values of a switch that start with `typed`.
fn switch_values(world: &World, switch: &str, typed: &str) -> Vec<Item> {
    crate::switches::values(world, switch)
        .into_iter()
        .filter(|value| value.starts_with(typed))
        .map(|value| Item {
            label: value.clone(),
            insert: value,
            kind: ItemKind::Keyword,
            detail: eco_format!("a value of the switch `{switch}`"),
        })
        .collect()
}

/// Completion in an `@variant` scope (SPEC §6.1): variants, switches and
/// their values. `content` for a scoped rule's, else a stylesheet's.
fn scope(world: &World, lead: &str, typed: &str, content: bool) -> Option<Vec<Item>> {
    use crate::switches::InScope;
    Some(match crate::switches::in_scope(lead, content)? {
        InScope::Variant => variants(world, typed),
        InScope::Switch => switches(world, "", "=", typed),
        InScope::Value(switch) => switch_values(world, &switch, typed),
    })
}

/// Completion in a string that names a variant or a switch's value: an
/// argument of `#in-variant` or `#except-variant`, or what a script compares
/// `variant` or a switch with.
fn named_in_string(
    world: &World,
    leaf: &LinkedNode<'_>,
    typed: &str,
    byte: usize,
) -> Option<Vec<Item>> {
    // After its closing quote, the string is complete.
    let closed = |text: &str| text.len() > 1 && text.ends_with('"');
    if leaf.kind() != SyntaxKind::Str || (byte == leaf.range().end && closed(leaf.leaf_text())) {
        return None;
    }
    let mut at = leaf.parent()?.clone();
    while matches!(at.kind(), SyntaxKind::Array | SyntaxKind::Parenthesized) {
        at = at.parent()?.clone();
    }
    if let Some(binary) = at.cast::<ast::Binary<'_>>() {
        return [binary.lhs(), binary.rhs()]
            .into_iter()
            .find_map(|side| match side {
                ast::Expr::Ident(ident) if ident.get() == "variant" => Some(variants(world, typed)),
                _ => crate::switches::read_by(side)
                    .map(|switch| switch_values(world, &switch, typed)),
            });
    }
    let field = at.cast::<ast::Named<'_>>().map(|n| n.name().get().clone());
    let args = if field.is_some() {
        at.parent()?.clone()
    } else {
        at
    };
    let call = args.parent()?.cast::<ast::FuncCall<'_>>()?;
    let ast::Expr::Ident(callee) = call.callee() else {
        return None;
    };
    let element = crate::definition::resolve_element(world, None, callee.get())?;
    if !crate::switches::takes_switches(&element) {
        return None;
    }
    Some(match field.as_deref() {
        None | Some("variant" | "variants") => variants(world, typed),
        Some(switch) => switch_values(world, switch, typed),
    })
}

/// The fields of the call whose arguments are `args`, less those given
/// already, that start with `typed`.
fn fields(world: &World, args: &LinkedNode<'_>, typed: &str) -> Option<Vec<Item>> {
    let call = args.parent().filter(|c| c.kind() == SyntaxKind::FuncCall)?;
    let (namespace, name) = match call.cast::<ast::FuncCall<'_>>()?.callee() {
        ast::Expr::Ident(ident) => (None, ident.get().clone()),
        ast::Expr::FieldAccess(access) => match access.target() {
            ast::Expr::Ident(ns) => (Some(ns.get().clone()), access.field().get().clone()),
            _ => return None,
        },
        _ => return None,
    };
    let element = crate::definition::resolve_element(world, namespace.as_deref(), &name)?;
    let schema = folio_core::model::editing_schema(world.db(), world.project(), &element)?;
    let given: Vec<EcoString> = args
        .children()
        .filter_map(|c| {
            let named = c.get().cast::<ast::Named<'_>>()?;
            Some(named.name().get().clone())
        })
        .collect();
    let own = schema
        .fields
        .iter()
        .map(|f| (EcoString::from(f.name.as_str()), type_text(&f.ty)));
    let universal = UNIVERSAL_FIELDS
        .iter()
        .map(|f| (EcoString::from(*f), EcoString::from("every element")));
    Some(
        own.chain(universal)
            .filter(|(name, _)| name.starts_with(typed) && !given.contains(name))
            // A condition's switches are fields of their own.
            .filter(|(name, _)| !(crate::switches::takes_switches(&element) && name == "switches"))
            .map(|(name, detail)| Item {
                insert: eco_format!("{name}: "),
                label: name,
                kind: ItemKind::Field,
                detail,
            })
            .collect(),
    )
}

/// Completion in a stylesheet.
fn stylesheet(world: &World, lead: &str, typed: &str) -> Option<Vec<Item>> {
    if lead.ends_with("#{") {
        return Some(labels(world, typed));
    }
    if let Some(items) = scope(world, lead, typed, false) {
        return Some(items);
    }
    match block(lead) {
        Block::Selector => {
            if let Some(before) = lead.strip_suffix(':') {
                return pseudo_classes(world, before, typed);
            }
            if lead.ends_with(['$', '#', '@', '[', '=', '"']) {
                return None;
            }
            let mut items = elements(world, typed, false);
            items.extend(parts(world, typed));
            Some(items)
        }
        Block::Property => {
            if lead.ends_with(['$', '#', '@']) {
                return None;
            }
            Some(properties(world, typed))
        }
        Block::Layout => {
            if lead.ends_with(['$', '#', '@']) {
                return None;
            }
            let item = Item {
                label: ALIGN_AREAS.into(),
                kind: ItemKind::Property,
                detail: "where the areas that share a top stand, initially auto".into(),
                insert: eco_format!("{ALIGN_AREAS}: "),
            };
            Some(match ALIGN_AREAS.starts_with(typed) {
                true => vec![item],
                false => Vec::new(),
            })
        }
        Block::Slot => {
            if lead.ends_with(['$', '#', '@']) {
                return None;
            }
            Some(slots(typed))
        }
        Block::SlotValue => lead
            .ends_with('$')
            .then(|| tokens(world, typed))
            .or_else(|| (!lead.ends_with(['#', '@', '"'])).then(|| tokens(world, typed))),
        Block::None => None,
        Block::Value(property) => {
            if lead.ends_with('$') {
                return Some(tokens(world, typed));
            }
            if lead.ends_with(['#', '@', '"']) {
                return None;
            }
            let mut items = keywords(world, &property, typed);
            items.extend(tokens(world, typed));
            Some(items)
        }
    }
}

/// Whether a byte stands in a comment, or at the end of one that goes on.
fn in_comment(source: &folio_syntax::Source, byte: usize) -> bool {
    let root = LinkedNode::new(source.root());
    root.leaf_at(byte, Side::Before)
        .is_some_and(|leaf| match leaf.kind() {
            SyntaxKind::LineComment => true,
            SyntaxKind::BlockComment => {
                byte < leaf.range().end || !leaf.leaf_text().ends_with("*/")
            }
            _ => false,
        })
}

/// The pseudo-classes that need an argument are written with its opening
/// parenthesis, as they are offered.
const PSEUDO_CLASSES: &[(&str, &str)] = &[
    ("first", "the first among its siblings"),
    ("last", "the last among its siblings"),
    ("nth(", "the n-th among its siblings, from 1"),
    ("nth-col(", "a cell of a table's n-th column"),
    ("nth-row(", "a cell of a table's n-th row"),
    ("header", "a cell of a table's header"),
    ("has(", "one with such a child"),
    ("not(", "one that is not such"),
    ("step(", "in the steps given, such as `2-`"),
];

/// The pseudo-classes of a page.
const PAGE_PSEUDO_CLASSES: &[(&str, &str)] = &[
    ("first", "the first page"),
    ("left", "a left page"),
    ("right", "a right page"),
    ("not(", "a page that is not such"),
];

/// The pseudo-classes that may stand after the compound that ends `before`,
/// a stylesheet's text up to the `:`, starting with `typed` (SPEC §5.1): the
/// states its element's component declares first. `None` where the `:` is no
/// selector's, such as after a token's name.
fn pseudo_classes(world: &World, before: &str, typed: &str) -> Option<Vec<Item>> {
    let (around, compound) = last_compound(before);
    let in_string = !compound.matches('"').count().is_multiple_of(2);
    if in_string || compound.starts_with(['$', '@']) {
        return None;
    }
    // After a space, a `:` stands alone: `heading :first`.
    let name = compound
        .find([':', '[', '#', '*'])
        .map_or(compound, |end| &compound[..end]);
    // In the parentheses of `:has(..)` or `:not(..)`.
    let within = around
        .strip_suffix('(')
        .map(|head| &head[head.rfind(':').map_or(0, |i| i + 1)..]);
    let page = match within {
        // `page:not(:first)` tests the page.
        Some("not") if name.is_empty() => {
            let head = &around[..around.len() - ":not(".len()];
            last_compound(head).1
        }
        _ => name,
    };
    let page = page.split([':', '.']).next() == Some("page");
    let mut items = Vec::new();
    let mut push = |label: &str, detail: EcoString| {
        if label.starts_with(typed) && !items.iter().any(|i: &Item| i.label == label) {
            items.push(Item {
                label: label.into(),
                insert: label.into(),
                kind: ItemKind::Keyword,
                detail,
            });
        }
    };
    // An element at rest has the look of the rules without states, so none
    // stands in a `:not(..)`.
    if within != Some("not") && !page {
        for (element, state) in states(world, name) {
            push(&state, eco_format!("a state of `{element}`"));
        }
    }
    let known = if page {
        PAGE_PSEUDO_CLASSES
    } else {
        PSEUDO_CLASSES
    };
    for (label, detail) in known {
        let fits = match within {
            // A child is seen without its place or children.
            Some("has") => *label == "not(",
            Some("not") => !matches!(*label, "not(" | "step("),
            _ => true,
        };
        if fits {
            push(label, (*detail).into());
        }
    }
    Some(items)
}

/// The text before the compound selector that a text ends with, and the
/// compound: `question ` and `part.hard:not(.a)`. What stands in brackets,
/// parentheses or a label's braces belongs to it.
fn last_compound(text: &str) -> (&str, &str) {
    let mut closed = 0usize;
    for (i, c) in text.char_indices().rev() {
        match c {
            ')' | ']' => closed += 1,
            // A label's, unless it ends a block.
            '}' if closed > 0
                || text[..i]
                    .rfind('{')
                    .is_some_and(|o| text[..o].ends_with('#')) =>
            {
                closed += 1;
            }
            '(' | '[' if closed > 0 => closed -= 1,
            '{' if closed > 0 => closed -= 1,
            _ if closed > 0 => {}
            '(' | '[' | '{' | '}' | '>' | '+' | ',' | ';' | '/' => {
                return text.split_at(i + c.len_utf8());
            }
            c if c.is_whitespace() => return text.split_at(i + c.len_utf8()),
            _ => {}
        }
    }
    ("", text)
}

/// The states that components declare for the element a compound starts
/// with (`slider`, `inputs.slider.wide`), each with its element: none where
/// it names no element.
fn states(world: &World, name: &str) -> Vec<(EcoString, EcoString)> {
    let Some(host) = folio_core::db::component_host(world.db(), world.project()).as_ref() else {
        return Vec::new();
    };
    let mut parts = name.split('.');
    let (first, second) = (parts.next().unwrap_or_default(), parts.next());
    let Some(element) = second
        .and_then(|name| crate::definition::resolve_element(world, Some(first), name))
        .or_else(|| crate::definition::resolve_element(world, None, first))
    else {
        return Vec::new();
    };
    let mut found = Vec::new();
    for component in host.components() {
        let namespace = component.manifest.namespace();
        for declared in &component.declarations.states {
            if element.namespace.as_ref() == Some(&namespace) && element.name == declared.element {
                let states = declared.states.iter();
                found.extend(states.map(|s| (declared.element.as_str().into(), s.as_str().into())));
            }
        }
    }
    found
}

/// Where in a stylesheet a place is.
enum Block {
    /// Where a selector stands.
    Selector,
    /// Inside a rule's block, where a declaration's property is written.
    Property,
    /// After the `:` of the property named.
    Value(EcoString),
    /// In a slide layout, where an area or `align-areas` is declared.
    Layout,
    /// In `@export theme { .. }`, where a theme slot is mapped.
    Slot,
    /// After a theme slot's `:`.
    SlotValue,
    /// Where nothing is completed: in a render template.
    None,
}

/// What kind of block a `{` opens.
#[derive(Debug, Copy, Clone, Eq, PartialEq)]
enum Open {
    /// A rule's block of declarations.
    Rule,
    /// A slide layout: declarations of areas, and their rules.
    Layout,
    /// An at-rule's block of rules: `@variant`, `@target`.
    At,
    /// `@export theme`: declarations that map theme slots.
    Export,
    /// A render template, which is code.
    Render,
}

/// Where in a stylesheet the end of `lead` is, by the braces before it:
/// `#{label}` and strings and comments do not count.
fn block(lead: &str) -> Block {
    let mut open: Vec<Open> = Vec::new();
    // Where the text of the current statement starts.
    let mut statement = 0;
    let bytes = lead.as_bytes();
    let mut i = 0;
    while i < bytes.len() {
        match bytes[i] {
            // A comment is no part of the statement it stands before.
            b'/' if bytes.get(i + 1) == Some(&b'/') => {
                let begin = i;
                i = lead[i..].find('\n').map_or(bytes.len(), |n| i + n);
                if lead[statement..begin].trim().is_empty() {
                    statement = i;
                }
                continue;
            }
            b'/' if bytes.get(i + 1) == Some(&b'*') => {
                let begin = i;
                i = lead[i + 2..]
                    .find("*/")
                    .map_or(bytes.len(), |n| i + 2 + n + 2);
                if lead[statement..begin].trim().is_empty() {
                    statement = i;
                }
                continue;
            }
            // To the closing quote, past escaped ones.
            b'"' => {
                let mut j = i + 1;
                while j < bytes.len() && bytes[j] != b'"' {
                    j += if bytes[j] == b'\\' { 2 } else { 1 };
                }
                i = (j + 1).min(bytes.len());
                continue;
            }
            b'#' if bytes.get(i + 1) == Some(&b'{') => {
                i = lead[i..].find('}').map_or(bytes.len(), |n| i + n + 1);
                continue;
            }
            b'{' => {
                let head = lead[statement..i].trim_start();
                open.push(
                    if open.last() == Some(&Open::Render)
                        || (head == "render"
                            || head.starts_with("render ")
                            || head.starts_with("render\t")
                            || head.starts_with("render\n"))
                    {
                        Open::Render
                    } else if head.starts_with("@export") {
                        Open::Export
                    } else if head
                        .strip_prefix("slide-layout")
                        .is_some_and(|rest| rest.starts_with([' ', '\t', '\n', '"']))
                    {
                        Open::Layout
                    } else if head.starts_with('@') {
                        Open::At
                    } else {
                        Open::Rule
                    },
                );
                statement = i + 1;
            }
            b'}' => {
                open.pop();
                statement = i + 1;
            }
            b';' => statement = i + 1,
            _ => {}
        }
        i += 1;
    }
    let current = &lead[statement.min(lead.len())..];
    match (open.last(), current.split_once(':')) {
        (None | Some(Open::At), _) => Block::Selector,
        (Some(Open::Render), _) => Block::None,
        (Some(Open::Export), Some(_)) => Block::SlotValue,
        (Some(Open::Export), None) => Block::Slot,
        (Some(Open::Layout), None) => Block::Layout,
        (Some(Open::Rule | Open::Layout), Some((property, _))) => {
            Block::Value(property.trim().into())
        }
        (Some(Open::Rule), None) => Block::Property,
    }
}

/// The slots of the Office theme that `@export theme` maps, starting with
/// `typed` (SPEC §11.2).
fn slots(typed: &str) -> Vec<Item> {
    let colours = folio_core::style::COLOR_SLOTS
        .iter()
        .map(|s| (*s, "colour slot of the Office theme"));
    let fonts = folio_core::style::FONT_SLOTS
        .iter()
        .map(|s| (*s, "font slot of the Office theme"));
    colours
        .chain(fonts)
        .filter(|(slot, _)| slot.starts_with(typed))
        .map(|(slot, detail)| Item {
            label: slot.into(),
            kind: ItemKind::Property,
            detail: detail.into(),
            insert: eco_format!("{slot}: "),
        })
        .collect()
}

/// The labels the project writes, that start with `typed`, each once.
fn labels(world: &World, typed: &str) -> Vec<Item> {
    let mut seen: BTreeMap<EcoString, EcoString> = BTreeMap::new();
    for (name, at) in crate::rename::labels(world) {
        if !name.starts_with(typed) || seen.contains_key(&name) {
            continue;
        }
        let line = world
            .source(&at.path)
            .map_or(0, |s| s.text()[..at.range.start].matches('\n').count() + 1);
        seen.insert(name, eco_format!("{}:{line}", at.path));
    }
    seen.into_iter()
        .map(|(name, detail)| Item {
            insert: name.clone(),
            label: name,
            kind: ItemKind::Label,
            detail,
        })
        .collect()
}

/// The elements whose names start with `typed`: the built-in ones (those a
/// call can make, when `calls`), the project's own, and each component's,
/// qualified and, where the name resolves to it, unqualified. Typed with a
/// namespace (`house.`), that namespace's alone.
pub(crate) fn elements(world: &World, typed: &str, calls: bool) -> Vec<Item> {
    let db = world.db();
    let project = world.project();
    let mut items = Vec::new();
    let mut push = |label: EcoString, detail: EcoString| {
        // A qualified name also matches by its name, without its namespace.
        let fits = label.starts_with(typed)
            || (!typed.contains('.')
                && label
                    .split_once('.')
                    .is_some_and(|(_, name)| name.starts_with(typed)));
        if fits && !items.iter().any(|i: &Item| i.label == label) {
            items.push(Item {
                insert: label.clone(),
                label,
                kind: ItemKind::Element,
                detail,
            });
        }
    };
    let host = folio_core::db::component_host(db, project).as_ref();
    // The project's own elements first: their names win over built-in ones.
    let mut components: Vec<_> = host.into_iter().flat_map(|h| h.components()).collect();
    components.sort_by_key(|c| c.name().as_str() != folio_core::eval::PROJECT);
    for component in components
        .iter()
        .filter(|c| c.name().as_str() == folio_core::eval::PROJECT)
    {
        for schema in &component.declarations.elements {
            push(schema.name.as_str().into(), "this project".into());
        }
    }
    for builtin in folio_core::model::builtins() {
        if !calls || builtin.callable {
            push(builtin.schema.name.as_str().into(), "built in".into());
        }
    }
    let Some(host) = host else {
        return items;
    };
    for component in host.components() {
        let namespace = component.manifest.namespace();
        let own = component.name().as_str() == folio_core::eval::PROJECT;
        // With the elements of its aggregates, which content calls too
        // (`#exam.total-marks()`, D-72-1).
        for schema in component.elements() {
            let name = schema.name.as_str();
            let detail: EcoString = if own {
                "this project".into()
            } else {
                eco_format!("component `{}`", component.name())
            };
            let unqualified = QualifiedName::new(name)
                .and_then(|n| host.element(&n).ok())
                .is_some_and(|r| r.component.name() == component.name());
            if own || unqualified {
                push(name.into(), detail.clone());
            }
            if !own {
                push(eco_format!("{namespace}.{name}"), detail);
            }
        }
    }
    items
}

/// The parts selectors can name, starting with `typed`: the slots and
/// content fields of the elements in use, `page`, and the parts that hold
/// an element's marker and its trailer (SPEC §5.1).
fn parts(world: &World, typed: &str) -> Vec<Item> {
    let db = world.db();
    let project = world.project();
    let mut names: BTreeMap<EcoString, EcoString> = BTreeMap::new();
    names.insert("page".into(), "page master".into());
    let marker = "an element's number or bullet";
    names.insert(folio_core::style::MARKER_PART.into(), marker.into());
    let trailer = "what an element's `trailer` sets";
    names.insert(folio_core::style::TRAILER_PART.into(), trailer.into());
    let mut take = |schema: &folio_component::ElementSchema| {
        if let Body::Slots(slots) = &schema.body {
            for slot in slots {
                names
                    .entry(slot.name.as_str().into())
                    .or_insert_with(|| eco_format!("slot of `{}`", schema.name));
            }
        }
        for field in &schema.fields {
            if field.ty == FieldType::Content && field.name.as_str() != "body" {
                names
                    .entry(field.name.as_str().into())
                    .or_insert_with(|| eco_format!("part of `{}`", schema.name));
            }
        }
    };
    for builtin in folio_core::model::builtins() {
        take(&builtin.schema);
    }
    if let Some(host) = folio_core::db::component_host(db, project).as_ref() {
        for component in host.components() {
            for schema in &component.declarations.elements {
                take(schema);
            }
        }
    }
    names
        .into_iter()
        .filter(|(name, _)| name.starts_with(typed))
        .map(|(name, detail)| Item {
            insert: name.clone(),
            label: name,
            kind: ItemKind::Part,
            detail,
        })
        .collect()
}

/// The properties of the project's first build, that start with `typed`:
/// built-in ones, and a component's qualified and, as the lockfile binds
/// the name, unqualified.
fn properties(world: &World, typed: &str) -> Vec<Item> {
    let Some(props) = registry(world) else {
        return Vec::new();
    };
    let host = folio_core::db::component_host(world.db(), world.project()).as_ref();
    let mut items = Vec::new();
    for (_, prop) in props.iter() {
        let qualified = prop.name.to_string();
        let mut labels = vec![EcoString::from(qualified.as_str())];
        if prop.name.namespace.is_some() {
            let short = QualifiedName::new(prop.name.name.as_str());
            let bound = short
                .and_then(|n| host?.property(&n).ok())
                .is_some_and(|r| Some(r.component.manifest.namespace()) == prop.name.namespace);
            if bound {
                labels.push(prop.name.name.as_str().into());
            }
        }
        for label in labels {
            if label.starts_with(typed) {
                items.push(Item {
                    insert: eco_format!("{label}: "),
                    label,
                    kind: ItemKind::Property,
                    detail: property_detail(prop),
                });
            }
        }
    }
    items
}

/// A property's type and initial value, as a completion's detail.
pub(crate) fn property_detail(prop: &folio_core::style::Property) -> EcoString {
    eco_format!(
        "{}, initially {}{}",
        property_type_text(&prop.ty),
        crate::explain::value_text(&prop.initial),
        if prop.inherited { ", inherited" } else { "" }
    )
}

/// The keywords a property's type takes, that start with `typed`.
fn keywords(world: &World, property: &str, typed: &str) -> Vec<Item> {
    if property == ALIGN_AREAS {
        return ALIGN_AREAS_VALUES
            .into_iter()
            .filter(|word| word.starts_with(typed))
            .map(|word| Item {
                insert: word.into(),
                label: word.into(),
                kind: ItemKind::Keyword,
                detail: eco_format!("a value of `{property}`"),
            })
            .collect();
    }
    let Some(props) = registry(world) else {
        return Vec::new();
    };
    let Some(prop) = QualifiedName::new(property)
        .and_then(|n| props.find(&n))
        .or_else(|| {
            // An unqualified name of a component's property, as the
            // lockfile binds it.
            let host = folio_core::db::component_host(world.db(), world.project()).as_ref()?;
            let resolved = host.property(&QualifiedName::new(property)?).ok()?;
            let ns = resolved.component.manifest.namespace();
            props
                .iter()
                .find(|(_, p)| {
                    p.name.name.as_str() == property && p.name.namespace.as_ref() == Some(&ns)
                })
                .map(|(id, _)| id)
        })
    else {
        return Vec::new();
    };
    let mut words = Vec::new();
    collect_keywords(&props.get(prop).ty, &mut words);
    words.dedup();
    words
        .into_iter()
        .filter(|w| w.starts_with(typed))
        .map(|word| Item {
            insert: word.clone(),
            label: word,
            kind: ItemKind::Keyword,
            detail: eco_format!("a value of `{property}`"),
        })
        .collect()
}

/// The keywords a property type takes, in order.
fn collect_keywords(ty: &PropertyType, out: &mut Vec<EcoString>) {
    let mut push = |word: &str| {
        if !out.iter().any(|w| w == word) {
            out.push(word.into());
        }
    };
    match ty {
        PropertyType::None => push("none"),
        PropertyType::Auto => push("auto"),
        PropertyType::Bool => {
            push("true");
            push("false");
        }
        PropertyType::Keyword(words) | PropertyType::Call(words) => {
            for word in words {
                push(word.as_str());
            }
        }
        PropertyType::List(item) => collect_keywords(item, out),
        PropertyType::AnyOf(types) => {
            for ty in types {
                collect_keywords(ty, out);
            }
        }
        _ => {}
    }
}

/// The tokens the project's stylesheets define, that start with `typed`
/// after their `$`.
fn tokens(world: &World, typed: &str) -> Vec<Item> {
    let mut found: BTreeMap<EcoString, EcoString> = BTreeMap::new();
    // The project's stylesheets that its builds read: a package's tokens
    // are its own (D-385-1).
    let packages = folio_core::package::packages(world.db(), world.project());
    let read = crate::definition::files_read(world);
    for project_path in world.source_paths() {
        let path = project_path.as_str();
        if !path.ends_with(".fsty")
            || !read.contains(path)
            || folio_core::package::package_of(packages, project_path).is_some()
        {
            continue;
        }
        let Some(source) = world.source(path) else {
            continue;
        };
        fn visit(node: &LinkedNode<'_>, path: &str, out: &mut BTreeMap<EcoString, EcoString>) {
            if node.kind() == SyntaxKind::TokenDecl {
                if let Some(name) = node.children().find(|c| c.kind() == SyntaxKind::TokenName) {
                    out.entry(name.leaf_text().clone())
                        .or_insert_with(|| path.into());
                }
                return;
            }
            for child in node.children() {
                visit(&child, path, out);
            }
        }
        visit(&LinkedNode::new(source.root()), path, &mut found);
    }
    found
        .into_iter()
        .filter(|(name, _)| name.trim_start_matches('$').starts_with(typed))
        .map(|(name, path)| Item {
            insert: name.clone(),
            label: name,
            kind: ItemKind::Token,
            detail: eco_format!("token of {path}"),
        })
        .collect()
}

/// The properties of the project's first build.
pub(crate) fn registry(world: &World) -> Option<std::sync::Arc<folio_core::style::Properties>> {
    let (variant, target) = world.builds().into_iter().next()?;
    crate::stage(world, || {
        let db = world.db();
        let build = folio_core::db::Build::new(db, world.project(), target, variant);
        folio_core::style::cascade(db, build).properties.clone()
    })
    .ok()
}

/// A field type, as a completion's detail.
fn type_text(ty: &FieldType) -> EcoString {
    crate::definition::type_text(ty).into()
}

/// A property type, as a stylesheet's reader would name it.
pub(crate) fn property_type_text(ty: &PropertyType) -> String {
    match ty {
        PropertyType::None => "none".into(),
        PropertyType::Auto => "auto".into(),
        PropertyType::Bool => "bool".into(),
        PropertyType::Int => "integer".into(),
        PropertyType::Number => "number".into(),
        PropertyType::Length => "length".into(),
        PropertyType::Ratio => "ratio".into(),
        PropertyType::Color => "colour".into(),
        PropertyType::Duration => "duration".into(),
        PropertyType::Fraction => "fraction".into(),
        PropertyType::Str => "string".into(),
        PropertyType::Keyword(words) => {
            let words: Vec<&str> = words.iter().map(|w| w.as_str()).collect();
            words.join(" | ")
        }
        PropertyType::List(item) => format!("list of {}", property_type_text(item)),
        PropertyType::Call(words) => {
            let words: Vec<String> = words.iter().map(|w| format!("{w}(..)")).collect();
            words.join(" | ")
        }
        PropertyType::AnyOf(types) => {
            let types: Vec<String> = types.iter().map(property_type_text).collect();
            types.join(" | ")
        }
        PropertyType::Any => "any".into(),
        PropertyType::Template => "render template".into(),
    }
}
