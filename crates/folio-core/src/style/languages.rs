//! The languages of the texts of a build, for what reads content as plain
//! text (SPEC §7.2, D-1858-1): the entries of contents lists, bookmarks,
//! slide titles and speaker notes write each quotation mark as the text
//! they read shows it.

use std::hash::{Hash, Hasher};

use ecow::EcoVec;
use folio_component::{Location, Name, Value};
use folio_text::{Lang, Quotes};

use super::props::{PropId, Properties};
use super::selector::NodeName;
use super::tree::{StyledNode, styles};
use crate::db::{Build, Db};
use crate::hash::FastMap;

/// An element, or a part of one.
type Place = (Location, Option<Name>);

/// The quotation marks of a build's texts, by element and part.
#[derive(Debug, Clone)]
pub struct Languages {
    /// Those of the document.
    base: Quotes,
    /// Those of the elements and parts that have others than the document
    /// or than what holds them, in document order.
    others: EcoVec<(Place, Quotes)>,
    /// [`Self::others`], by place.
    index: FastMap<Place, Quotes>,
}

impl PartialEq for Languages {
    fn eq(&self, other: &Self) -> bool {
        // The index is made from the list.
        self.base == other.base && self.others == other.others
    }
}

impl Eq for Languages {}

impl Hash for Languages {
    fn hash<H: Hasher>(&self, state: &mut H) {
        self.base.hash(state);
        self.others.hash(state);
    }
}

impl Languages {
    /// One language's quotation marks for every text.
    pub fn one(quotes: Quotes) -> Self {
        Self {
            base: quotes,
            others: EcoVec::new(),
            index: FastMap::default(),
        }
    }

    fn of(root: &StyledNode, props: &Properties, default: &Lang) -> Self {
        fn walk(
            node: &StyledNode,
            around: Quotes,
            quotes: &dyn Fn(&StyledNode, Quotes) -> Quotes,
            out: &mut Languages,
        ) {
            let own = quotes(node, around);
            if own != out.base || own != around {
                let part = match &node.name {
                    NodeName::Part(name) => Some(name.clone()),
                    _ => None,
                };
                let place = (node.location, part);
                out.others.push((place.clone(), own));
                out.index.insert(place, own);
            }
            for child in &node.children {
                walk(child, own, quotes, out);
            }
        }
        let id = props.builtin("lang");
        let quotes = |node: &StyledNode, around| quotes_of(node, props, id).unwrap_or(around);
        let base = quotes(root, default.quotes());
        let mut out = Self::one(base);
        walk(root, base, &quotes, &mut out);
        out
    }

    /// The quotation marks of the text at a place: those of the innermost
    /// element or part around it that has a style.
    pub fn quotes(&self, at: &TextPlace<'_>) -> Quotes {
        if self.index.is_empty() {
            return self.base;
        }
        let mut within = Some(at);
        while let Some(at) = within {
            let part = Name::new(at.field).and_then(|n| self.index.get(&(at.location, Some(n))));
            if let Some(quotes) = part.or_else(|| self.index.get(&(at.location, None))) {
                return *quotes;
            }
            within = at.outer;
        }
        self.base
    }
}

/// The quotation marks of a styled node's computed `lang`.
fn quotes_of(node: &StyledNode, props: &Properties, lang: PropId) -> Option<Quotes> {
    match node.style.value(props, lang) {
        Some(Value::Str(tag)) => Lang::new(tag).map(|lang| lang.quotes()),
        _ => None,
    }
}

/// Where content that is read stands: the field of an element that holds
/// it, and what that element stands in, as far as the reading began.
#[derive(Debug, Clone, Copy)]
pub struct TextPlace<'a> {
    location: Location,
    field: &'a str,
    outer: Option<&'a TextPlace<'a>>,
}

impl<'a> TextPlace<'a> {
    /// In a field of the element at `location`.
    pub fn new(location: Location, field: &'a str) -> Self {
        Self {
            location,
            field,
            outer: None,
        }
    }

    /// In a field of an element that stands here.
    pub fn inside(&'a self, location: Location, field: &'a str) -> Self {
        Self {
            location,
            field,
            outer: Some(self),
        }
    }
}

/// The languages of the texts of a build, by the styles of the Style stage,
/// which hold what the variant does not show and what stands on no slide.
pub fn languages<'db>(db: &'db dyn Db, build: Build<'db>) -> &'db Languages {
    build_languages(db, build.base(db))
}

#[salsa::tracked(returns(ref))]
fn build_languages(db: &dyn Db, build: Build<'_>) -> Languages {
    let default = Lang::new(build.project(db).manifest(db).project.lang.v.as_str())
        .unwrap_or_else(Lang::english);
    match styles(db, build) {
        Some(styled) => Languages::of(&styled.root, &styled.properties, &default),
        None => Languages::one(default.quotes()),
    }
}
