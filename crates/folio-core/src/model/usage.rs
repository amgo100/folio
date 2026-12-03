//! What a document uses: the elements it holds, by name, and whether any
//! field holds a start condition or a published-value reference (SPEC
//! §10.3, §10.6). The checks of features a document may not use (dynamic
//! elements and inputs, live regions, slides, components' lints) read it
//! to skip their walks of the whole tree when there is nothing to find
//! (#967).
//!
//! Each top-level block is looked at by a query of its own, so that an
//! edit looks again only at the blocks it changed, and the document's
//! answer, the union of its blocks', stays equal across an edit that adds
//! no new kind of element, so the queries that read it are not run again.

use std::collections::{BTreeSet, HashSet};
use std::sync::Arc;

use folio_component::{Name, QualifiedName};

use crate::db::{Db, Project};
use crate::eval::{Content, Element, Node, PUBLISHED, TRIGGER, Value};

use super::tree::document;

/// What a document, or one block of it, uses.
#[derive(Debug, Clone, Default, Eq, PartialEq, Hash)]
pub struct Uses {
    /// The names of the elements it holds, anywhere in its fields.
    pub names: BTreeSet<QualifiedName>,
    /// Whether a field holds, anywhere in it, a dictionary with a start
    /// condition's or a published-value reference's key: a superset of the
    /// triggers and references the checks of dynamic elements read.
    pub refs: bool,
}

impl Uses {
    /// Whether it holds an element of a built-in name, such as `live`.
    pub fn builtin(&self, name: &str) -> bool {
        self.names
            .iter()
            .any(|n| n.namespace.is_none() && n.name.as_str() == name)
    }

    /// Whether it holds an element of a component's namespace.
    pub fn namespace(&self, namespace: &Name) -> bool {
        self.names
            .iter()
            .any(|n| n.namespace.as_ref() == Some(namespace))
    }

    fn extend(&mut self, other: &Uses) {
        self.names.extend(other.names.iter().cloned());
        self.refs |= other.refs;
    }
}

/// What the document tree of a variant and a version uses, before Select:
/// a superset of what any build of it shows. `None` when the document
/// could not be built.
#[salsa::tracked(returns(ref))]
pub fn uses(
    db: &dyn Db,
    project: Project,
    variant: Option<Name>,
    version: Option<Name>,
) -> Option<Arc<Uses>> {
    let doc = document(db, project, variant, version).as_ref()?;
    let root = &doc.root;
    let mut out = Uses::default();
    out.names.insert(root.name.clone());
    let mut blocks = Vec::new();
    {
        let mut walk = Walk::new(&mut out);
        for (_, value) in root.fields.iter() {
            // The document's blocks each by their own query; anything else
            // in its fields here.
            match value {
                Value::Content(content) => {
                    for node in content.nodes() {
                        match node {
                            Node::Element(block) => blocks.push(block),
                            node => walk.node(node),
                        }
                    }
                }
                value => walk.value(value),
            }
        }
    }
    for block in blocks {
        out.extend(block_uses(db, project, block.clone()));
    }
    Some(Arc::new(out))
}

/// What a block of the document uses.
///
/// It reads the project's sources first, for their durability, as
/// `located` does: salsa reclaims the keys a query interns, once stale,
/// only when it has read an input of low durability (#956).
#[salsa::tracked(returns(ref))]
fn block_uses(db: &dyn Db, project: Project, element: Element) -> Uses {
    let _ = project.sources(db);
    let mut out = Uses::default();
    Walk::new(&mut out).element(&element);
    out
}

/// A walk of everything an element holds.
struct Walk<'a> {
    out: &'a mut Uses,
    /// The lists and dictionaries looked at, by their storage: a value
    /// shares its parts, so each is looked at once (#491).
    seen: HashSet<(usize, usize)>,
}

impl<'a> Walk<'a> {
    fn new(out: &'a mut Uses) -> Self {
        Self {
            out,
            seen: HashSet::new(),
        }
    }

    fn element(&mut self, element: &Element) {
        if !self.out.names.contains(&element.name) {
            // Cloned only when new.
            self.out.names.insert(element.name.clone());
        }
        for (_, value) in element.fields.iter() {
            self.value(value);
        }
    }

    fn content(&mut self, content: &Content) {
        // Content a script places many times is shared, and looked at once.
        let nodes = content.nodes();
        if !self.seen.insert((nodes.as_ptr() as usize, nodes.len())) {
            return;
        }
        for node in nodes {
            self.node(node);
        }
    }

    fn node(&mut self, node: &Node) {
        match node {
            Node::Element(element) => self.element(element),
            Node::Slot(slot) => self.content(&slot.body),
            _ => {}
        }
    }

    fn value(&mut self, value: &Value) {
        match value {
            Value::Content(content) => self.content(content),
            Value::Array(items) if self.seen.insert((items.storage(), items.len())) => {
                for item in items.iter() {
                    self.value(item);
                }
            }
            Value::Dict(dict) if self.seen.insert((dict.storage(), dict.len())) => {
                if dict.get(TRIGGER).is_some() || dict.get(PUBLISHED).is_some() {
                    self.out.refs = true;
                }
                for (_, item) in dict.iter() {
                    self.value(item);
                }
            }
            _ => {}
        }
    }
}
