//! The regions of a build's pages that a marking system reads (SPEC §11.1,
//! #1645): where each chosen element stands on each page it is on, in
//! page coordinates, for a scanned paper's marking file.
//!
//! An element's region on a page is the union of the boxes its instance
//! draws there: its block's slices and its parts' boxes, which carry its
//! location. A region inside another chosen element's box names that
//! element's region as its parent, so a part's answer space is inside the
//! part, and the part inside its question. An element that breaks across
//! pages has a region on each, numbered as slices of one.
//!
//! Which elements are chosen, and how the regions are written out, are
//! the caller's: this module only measures.

use std::collections::{HashMap, HashSet};

use folio_component::{Fragment, FragmentItem, Location, Point, Rect, Size};

use crate::Pages;

/// The regions of one page.
#[derive(Debug, Clone, PartialEq)]
pub struct PageRegions {
    /// The page's index in the build, from 0.
    pub index: usize,
    /// The page's size.
    pub size: Size,
    /// The chosen elements' regions on the page, in the order their boxes
    /// are first drawn.
    pub regions: Vec<Region>,
}

/// Where a chosen element stands on one page.
#[derive(Debug, Clone, PartialEq)]
pub struct Region {
    /// The element's number among the regions of the build, counted from 0
    /// in the order their first boxes are drawn: the same on every page
    /// the element is on.
    pub id: usize,
    /// The element's instance.
    pub location: Location,
    /// The union of its boxes on the page, from the page's top-left corner,
    /// y down.
    pub rect: Rect,
    /// Which slice of the element the page holds, and how many pages it is
    /// on, each counted from 1.
    pub slice: (usize, usize),
    /// The `id` of the nearest chosen element whose box holds it, if any.
    pub parent: Option<usize>,
}

/// The regions of the elements `chosen` names on each page of `pages`.
/// A page that holds none of them has an empty list.
pub fn element_regions(pages: &Pages, chosen: &HashSet<Location>) -> Vec<PageRegions> {
    let mut ids: HashMap<Location, usize> = HashMap::new();
    let mut parents: HashMap<Location, Option<Location>> = HashMap::new();
    let mut out: Vec<PageRegions> = Vec::with_capacity(pages.pages.len());
    for (index, page) in pages.pages.iter().enumerate() {
        let mut found: Vec<(Location, Rect)> = Vec::new();
        let mut walk = Walk {
            chosen,
            found: &mut found,
            ids: &mut ids,
            parents: &mut parents,
            around: Vec::new(),
        };
        walk.visit(&page.fragment, Point::zero());
        out.push(PageRegions {
            index,
            size: page.fragment.size,
            regions: found
                .into_iter()
                .map(|(location, rect)| Region {
                    id: ids[&location],
                    location,
                    rect,
                    slice: (0, 0),
                    parent: parents[&location].map(|p| ids[&p]),
                })
                .collect(),
        });
    }
    // Each element's slices, in page order.
    let mut count: HashMap<usize, usize> = HashMap::new();
    for page in &out {
        for region in &page.regions {
            *count.entry(region.id).or_default() += 1;
        }
    }
    let mut seen: HashMap<usize, usize> = HashMap::new();
    for page in &mut out {
        for region in &mut page.regions {
            let n = seen.entry(region.id).or_default();
            *n += 1;
            region.slice = (*n, count[&region.id]);
        }
    }
    out
}

/// A walk of one page's fragments.
struct Walk<'a> {
    chosen: &'a HashSet<Location>,
    /// The regions of the page, with their boxes so far.
    found: &'a mut Vec<(Location, Rect)>,
    /// Each element's id, by the order its first box is drawn in.
    ids: &'a mut HashMap<Location, usize>,
    /// Each element's nearest chosen element around it, where its first
    /// box is drawn.
    parents: &'a mut HashMap<Location, Option<Location>>,
    /// The chosen elements whose boxes hold the fragment being visited.
    around: Vec<Location>,
}

impl Walk<'_> {
    fn visit(&mut self, fragment: &Fragment, at: Point) {
        let location = Location {
            source: fragment.source,
            instance: fragment.instance,
        };
        let entered = location != Location::DETACHED
            && self.chosen.contains(&location)
            && self.around.last() != Some(&location);
        if entered {
            let rect = Rect::new(at, fragment.size);
            let next = self.ids.len();
            self.ids.entry(location).or_insert(next);
            let parent = self.around.last().copied();
            self.parents.entry(location).or_insert(parent);
            match self.found.iter_mut().find(|(l, _)| *l == location) {
                Some((_, union)) => *union = union_of(*union, rect),
                None => self.found.push((location, rect)),
            }
            self.around.push(location);
        }
        for (pos, item) in &fragment.items {
            if let FragmentItem::Group(group) = item {
                self.visit(group, Point::new(at.x + pos.x, at.y + pos.y));
            }
        }
        if entered {
            self.around.pop();
        }
    }
}

/// The smallest rectangle that holds both.
fn union_of(a: Rect, b: Rect) -> Rect {
    let x0 = a.origin.x.min(b.origin.x);
    let y0 = a.origin.y.min(b.origin.y);
    let x1 = (a.origin.x + a.size.width).max(b.origin.x + b.size.width);
    let y1 = (a.origin.y + a.size.height).max(b.origin.y + b.size.height);
    Rect::new(Point::new(x0, y0), Size::new(x1 - x0, y1 - y0))
}
