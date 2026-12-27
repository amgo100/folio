//! Dressing pages (SPEC §7.1): a body placed on its master with the master's
//! background and backdrop, and its headers and footers with the running
//! marks they print. None of it moves a break.

use std::sync::Arc;

use ecow::{EcoString, EcoVec};
use folio_component::{Fragment, FragmentItem, Location, Mark, PageView, Point, Value};

use super::build::Built;
use super::filled::Filled;
use super::number::PageCounts;
use super::{Input, PageBackdropText, assemble, content_hash, margin, mixed, page_hash};
use crate::fonts::Fonts;
use crate::layout::flow::Caches;
use crate::layout::furniture::{Furnisher, FurniturePart, counts_pages};
use crate::layout::master::PageMaster;
use crate::layout::{ReservedRegion, builtin};
use crate::style::{MasterStyle, PageBackdrop};

/// A page to dress: what its furniture is set from.
pub(super) struct Sheet<'a> {
    /// What furniture functions see of the page.
    pub(super) view: PageView,
    pub(super) master: PageMaster,
    pub(super) style: &'a MasterStyle,
    /// Whether it is a page of the `blank` master, which pads the document.
    pub(super) blank: bool,
}

/// What dressing a page gives beside its fragment.
pub(super) struct Dressed {
    /// The hash of what the page shows.
    pub(super) hash: u64,
    /// The boxes the backdrop reserves.
    pub(super) regions: EcoVec<ReservedRegion>,
    pub(super) furniture: EcoVec<FurniturePart>,
}

/// The backdrop of a page master placed on its pages.
struct PlacedBackdrop {
    backdrop: Arc<PageBackdrop>,
    master: PageMaster,
    /// What it draws, with its content hash.
    drawn: Option<(u64, Fragment)>,
    /// The boxes it reserves.
    regions: EcoVec<ReservedRegion>,
}

/// What dresses the pages of a build.
pub(super) struct Dresser<'a, 'f> {
    fonts: &'a Fonts,
    /// Sets the furniture, where the pages print any.
    furnisher: Option<Furnisher<'a, 'f>>,
    /// The text of the masters' backdrops, where the pages draw any.
    backdrop_text: Option<&'a PageBackdropText<'f>>,
    /// The backdrops of the masters placed, each once for its pages.
    backdrops: Vec<PlacedBackdrop>,
    /// Whether furniture prints how many pages the build has: it is then set
    /// once they are all laid out (D-1330-1).
    pub(super) counts: bool,
    /// The pages whose furniture waits for that count.
    waiting: Vec<Sheet<'a>>,
    /// The document's language, which furniture functions print words in.
    pub(super) lang: EcoString,
}

impl<'a, 'f> Dresser<'a, 'f> {
    pub(super) fn new(input: &'a Input<'f>, caches: Caches<'a>) -> Self {
        let props = input.props;
        let furnisher = input.furnish.map(|furnish| Furnisher {
            furnish,
            draw: input.draw,
            props,
            fonts: input.fonts,
            caches,
            host: input.host,
            call: input.call_furniture,
            doc: input.doc,
            deck: input.deck,
        });
        // `lang: auto` stands for the manifest's language.
        let lang = match input.text.root.style.value(props, builtin(props, "lang")) {
            Some(Value::Str(lang)) if !lang.is_empty() => lang.clone(),
            _ => input.lang.clone(),
        };
        Self {
            fonts: input.fonts,
            counts: furnisher.is_some() && counts_pages(input.styled),
            furnisher,
            backdrop_text: input.backdrop,
            backdrops: Vec::new(),
            waiting: Vec::new(),
            lang,
        }
    }

    /// Draws the backdrop and the furniture of `sheet` on its page, `page`,
    /// whose body has the hash `body`. Furniture that prints the count of
    /// pages waits for [`Self::furnish_counted`].
    pub(super) fn dress(&mut self, page: &mut Fragment, body: u64, sheet: Sheet<'a>) -> Dressed {
        let hash = page_hash(body, &sheet.master);
        let (hash, regions) = self.draw_backdrop(page, hash, &sheet);
        let mut dressed = Dressed {
            hash,
            regions,
            furniture: EcoVec::new(),
        };
        if self.counts {
            self.waiting.push(sheet);
        } else if let Some((group, parts)) = self.furniture(&sheet, None) {
            dressed.hash = mixed(hash, content_hash(&group));
            dressed.furniture = parts;
            page.push_fragment(Point::default(), group);
        }
        dressed
    }

    /// Draws the backdrop of a page's master on it, behind its body; the hash
    /// of what the page then shows, and the boxes the backdrop reserves.
    fn draw_backdrop(
        &mut self,
        page: &mut Fragment,
        hash: u64,
        sheet: &Sheet<'_>,
    ) -> (u64, EcoVec<ReservedRegion>) {
        let master = &sheet.master;
        let (Some(backdrop), Some(furnisher), Some(text_of)) = (
            &sheet.style.backdrop,
            self.furnisher.as_ref(),
            self.backdrop_text,
        ) else {
            return (hash, EcoVec::new());
        };
        let at = self
            .backdrops
            .iter()
            .position(|b| Arc::ptr_eq(&b.backdrop, backdrop) && b.master == *master)
            .unwrap_or_else(|| {
                let placed =
                    text_of(backdrop).map(|text| furnisher.place_page_backdrop(text, master));
                let group = placed
                    .as_ref()
                    .and_then(|placed| placed.fragment(master.size, self.fonts));
                self.backdrops.push(PlacedBackdrop {
                    backdrop: backdrop.clone(),
                    master: *master,
                    drawn: group.map(|group| (content_hash(&group), group)),
                    regions: placed.map(|placed| placed.regions).unwrap_or_default(),
                });
                self.backdrops.len() - 1
            });
        let PlacedBackdrop { drawn, regions, .. } = &self.backdrops[at];
        let Some((drawn, group)) = drawn else {
            return (hash, regions.clone());
        };
        assemble::insert_backdrop(page, master, group.clone());
        (mixed(hash, *drawn), regions.clone())
    }

    /// The headers and footers of a page (SPEC §7.1), in a build of `count`
    /// pages where they print it.
    fn furniture(
        &self,
        sheet: &Sheet<'_>,
        count: Option<&str>,
    ) -> Option<(Fragment, EcoVec<FurniturePart>)> {
        let furnisher = self.furnisher.as_ref()?;
        furnisher.furniture(&sheet.view, count, &sheet.master, sheet.style, sheet.blank)
    }

    /// Draws the furniture that waited for the count of pages, which
    /// `numbers` has, on the pages of `built`.
    pub(super) fn furnish_counted(&mut self, numbers: &PageCounts, built: &mut Built) {
        for sheet in std::mem::take(&mut self.waiting) {
            let at = sheet.view.number - 1;
            let count = built.pages.get(at).map(|page| numbers.last(&page.number));
            let Some((group, parts)) = self.furniture(&sheet, count.as_deref()) else {
                continue;
            };
            if let Some(page) = built.draw(at, Point::default(), group) {
                page.furniture = parts;
            }
        }
    }

    /// Draws the marker of a margin note moved on (SPEC §7.6), pointing to
    /// page `number`, on the page of its anchor.
    pub(super) fn mark(&self, built: &mut Built, marker: &margin::Pending<'_>, number: &str) {
        let furnisher = self.furnisher.as_ref();
        if let Some((at, drawn)) =
            furnisher.and_then(|f| margin::marker(f, marker, number, &self.lang))
        {
            built.draw(marker.page, at, drawn);
        }
    }
}

/// The running marks that headers and footers print (SPEC §7.8): the
/// furniture part of the flow state.
#[derive(Default)]
pub(super) struct RunningMarks {
    /// The last mark of each element set on the pages so far, in the order
    /// the elements first set one.
    carried: Vec<Mark>,
    /// The leaves of layout containers' child flows whose marks a page has
    /// set, by the container's leaf (#1120) and, for a container nested in
    /// others, its leaves of their child flows (#1207).
    child_marked: std::collections::HashSet<Vec<usize>>,
}

impl RunningMarks {
    /// The marks set on a page, in document order: at the leaves whose first
    /// line or part it places.
    pub(super) fn set_on(&mut self, page: &Filled<'_>) -> Vec<Mark> {
        let marks = &page.flow.marks;
        let from = page.state.item + usize::from(page.starts_inside());
        let lo = marks.partition_point(|(i, _)| *i < from);
        let hi = marks.partition_point(|(i, _)| *i < page.end());
        let mut placed: Vec<(Vec<usize>, &Mark)> = marks[lo..hi.max(lo)]
            .iter()
            .map(|(i, m)| (vec![*i], m))
            .collect();
        // And those of the leaves of a layout container's child flow it
        // sets, each once, at the first page that sets it (#1120), at any
        // depth of containers nested in one another (#1207).
        for (path, children) in &page.out.inner {
            let mut path = path.to_vec();
            path[0] += page.state.item;
            let Some(leaf) = page.container_at(&path) else {
                continue;
            };
            for &c in children {
                let mut at = path.clone();
                at.push(c);
                if !self.child_marked.insert(at.clone()) {
                    continue;
                }
                let marks = &leaf.flow.marks;
                let lo = marks.partition_point(|(i, _)| *i < c);
                let hi = marks.partition_point(|(i, _)| *i <= c);
                placed.extend(marks[lo..hi].iter().map(|(_, m)| (at.clone(), m)));
            }
        }
        // A leaf's own marks before those of the child flow it holds, and
        // those before the marks of the leaves after it.
        placed.sort_by(|(a, _), (b, _)| a.cmp(b));
        placed.into_iter().map(|(_, m)| m.clone()).collect()
    }

    /// What furniture functions see of page `number`: the marks carried
    /// into it, then those `set` on it.
    pub(super) fn view(&self, number: usize, set: &[Mark]) -> PageView {
        let marks = self
            .carried
            .iter()
            .map(|m| {
                let mut m = m.clone();
                m.here = false;
                m
            })
            .chain(set.iter().cloned())
            .collect();
        PageView::new(number, number.is_multiple_of(2), marks)
    }

    /// Carries the marks `set` on a page to the pages after it.
    pub(super) fn carry(&mut self, set: Vec<Mark>) {
        for mark in set {
            match self.carried.iter_mut().find(|m| m.element == mark.element) {
                Some(slot) => *slot = mark,
                None => self.carried.push(mark),
            }
        }
    }
}

/// A page of a master with `body` in its body region, the page and its
/// body as boxes of the document's root, `root`. The cache keeps bodies
/// whatever document and master they were made for, so pages are dressed
/// afterwards: a page whose master only places its body elsewhere, as a
/// mirrored master does, is dressed again, not broken again (SPEC §2.3).
pub(super) fn dress(body: &Fragment, root: Location, master: &PageMaster) -> Fragment {
    let mut body = body.clone();
    body.source = root.source;
    body.instance = root.instance;
    let mut page = Fragment::new(master.size).with_location(root);
    fill(&mut page, master);
    page.push_fragment(master.body.origin, body);
    page
}

/// Fills a page of a master with its background, if it has one (SPEC
/// §11.3): a rectangle the size of the page, behind all it shows.
pub(super) fn fill(page: &mut Fragment, master: &PageMaster) {
    if let Some(color) = master.background {
        page.push(
            Point::zero(),
            FragmentItem::shape(
                folio_component::Shape::filled(
                    folio_component::Path::rect(master.size.width, master.size.height),
                    color,
                ),
                folio_component::SourceRef::DETACHED,
            ),
        );
    }
}
