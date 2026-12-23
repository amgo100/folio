//! The column sets that layout sets as one column though their elements ask
//! for several (`Fragment::one_column`), as `column-min-lines` does with a
//! short set: Word and PowerPoint set the same ones as one column (SPEC
//! §13.2, D-1344-3).

use std::cell::OnceCell;
use std::collections::{HashMap, HashSet};

use folio_component::{Fragment, FragmentItem, Location};
use folio_core::db::{Build, Db};
use folio_core::text::{TextBlock, TextFlow};

/// The sets of one build, found the first time one is asked for: a document
/// without column sets is not laid out for them.
pub(crate) struct OneColumn<'a> {
    db: &'a dyn Db,
    build: Build<'a>,
    found: OnceCell<Found>,
}

#[derive(Default)]
struct Found {
    /// The elements that open a set of one column, or whose parts do, with
    /// the other elements in it, which tell an element's parts apart.
    sets: HashMap<Location, HashSet<Location>>,
    /// The elements in the sets of one column that a page opens for the
    /// blocks of the body, which are no element's (#1120).
    paged: HashSet<Location>,
}

impl<'a> OneColumn<'a> {
    pub(crate) fn new(db: &'a dyn Db, build: Build<'a>) -> Self {
        Self {
            db,
            build,
            found: OnceCell::new(),
        }
    }

    /// Whether layout sets the columns that `block` opens as one.
    pub(crate) fn set(&self, block: &TextBlock) -> bool {
        let Some(inside) = self.found().sets.get(&block.location) else {
            return false;
        };
        // Only an element's parts need telling apart.
        if block.part.is_none() {
            return true;
        }
        let mut held = HashSet::new();
        elements(block, block.location, &mut held);
        inside.is_empty() || held.is_empty() || !inside.is_disjoint(&held)
    }

    /// Whether the block at `location`, one of the body's own, stands in
    /// columns of its page that layout sets as one.
    pub(crate) fn paged(&self, location: Location) -> bool {
        self.found().paged.contains(&location)
    }

    fn found(&self) -> &Found {
        self.found.get_or_init(|| {
            // The last layout pass of the page-number fixpoint, which lays
            // the build out for measurement (SPEC §2.3).
            let settled = folio_core::pipeline::settle(self.db, self.build).clone();
            let pass = self.build.pass_of(self.db, settled);
            let mut found = Found::default();
            for page in folio_core::layout::pages(self.db, pass)
                .iter()
                .flat_map(|pages| &pages.pages)
            {
                walk(&page.fragment, false, &mut Vec::new(), &mut found);
            }
            found
        })
    }
}

/// Adds to `out` the elements in `block` but `own`, whose block it is.
fn elements(block: &TextBlock, own: Location, out: &mut HashSet<Location>) {
    for child in &block.children {
        if let TextFlow::Block(child) = child {
            if child.location != own {
                out.insert(child.location);
            }
            elements(child, own, out);
        }
    }
}

/// Finds the sets of one column in `fragment`, which is in those of the
/// elements `around` and, where `paged`, in a page's own.
fn walk(fragment: &Fragment, paged: bool, around: &mut Vec<Location>, found: &mut Found) {
    for (_, item) in &fragment.items {
        let FragmentItem::Group(group) = item else {
            continue;
        };
        let location = group.location();
        let detached = location == Location::DETACHED;
        if !detached {
            for set in around.iter().filter(|set| **set != location) {
                found.sets.entry(*set).or_default().insert(location);
            }
        }
        let opens = group.one_column && !detached;
        if opens {
            found.sets.entry(location).or_default();
            around.push(location);
        }
        if paged && !detached {
            found.paged.insert(location);
        }
        walk(group, paged || group.one_column && detached, around, found);
        if opens {
            around.pop();
        }
    }
}
