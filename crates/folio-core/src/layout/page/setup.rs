//! What a page is set up with: the master its first leaf asks for
//! ([`Masters`]), and the flow of the text in a body of that master's size
//! ([`Flows`]). [`Setup::prepare`] gives both for a page that starts at a
//! state of the flow.

use std::collections::HashMap;
use std::rc::Rc;

use ecow::{EcoString, EcoVec};
use folio_component::{Abs, Size, Value};

use super::floats::Limits;
use super::lookahead::{Frame, Start};
use super::{Furniture, Input, LayoutPart, Regions, spread};
use crate::layout::flow::{Caches, Flow, GridRegions, NoteWidths, Setting, Sizes};
use crate::layout::master::PageMaster;
use crate::layout::{Broken, Lines, builtin, lines_at};
use crate::style::{ComputedStyle, MasterStyle, Properties, Styled};
use crate::text::Text;

/// The masters of a build and the flows of its text in their bodies.
pub(super) struct Setup<'a> {
    pub(super) masters: Masters<'a>,
    flows: Flows<'a>,
    /// The width of each page's body, where it is not its master's
    /// ([`Regions::width`]).
    width: Option<&'a dyn Fn(usize) -> Abs>,
    /// Whether a block asks to be seen on one spread (SPEC §7.1).
    keeps_spreads: bool,
}

impl<'a> Setup<'a> {
    /// Builds the flow of the default master's body, calling `check` before
    /// each of its blocks.
    pub(super) fn new(
        input: &'a Input<'_>,
        caches: Caches<'a>,
        regions: Regions<'a>,
        check: &mut dyn FnMut(),
    ) -> Self {
        let masters = Masters::new(input, regions);
        Self {
            keeps_spreads: masters.two_sided && spread::any_kept(input.text, input.props),
            masters,
            flows: Flows::new(input, caches, regions, check),
            width: regions.width,
        }
    }

    /// Page `n`, which starts at `part` of the flow with index `at`. A page
    /// starts in the flow of its master's body; a band or a layout container
    /// that continues keeps the flow it started in, as a paragraph keeps its
    /// breaks.
    pub(super) fn prepare(
        &mut self,
        n: usize,
        at: usize,
        mut part: LayoutPart,
        check: &mut dyn FnMut(),
    ) -> Start {
        check();
        let dressing = Furniture::of(n, master_at(self.flows.get(at), part.state.item));
        let master = self.masters.of(&dressing);
        let mut to = at;
        if part.state.band.is_empty() && part.state.container.is_none() {
            to = self.flows.of(master.body.size, check);
            if to != at {
                let (from, to) = (self.flows.get(at), self.flows.get(to));
                part.state.item = from.leaf_in(part.state.item, to);
            }
        }
        let (built, flow) = &self.flows.all[to];
        Start {
            at: to,
            flow: flow.clone(),
            part,
            master,
            frame: self.frame(n, &master, built.width, &self.masters.style(&dressing).page),
        }
    }

    /// What the master of page `n` gives its body, in a flow built for a
    /// body `body` wide; `style` is its page style.
    fn frame(&self, n: usize, of: &PageMaster, body: Abs, style: &ComputedStyle) -> Frame {
        let margin = of.margin_column();
        let right = margin.is_some_and(|r| r.origin.x > of.body.origin.x);
        Frame {
            region: of.body.size,
            width: self.width.map_or(of.body.size.width, |f| f(n)),
            body,
            limits: self.masters.limits(style),
            margin: margin.map(|r| r.size.width),
            margin_right: right,
            margin_gap: margin.map_or(Abs::zero(), |r| {
                let gap = if right {
                    r.origin.x - (of.body.origin.x + of.body.size.width)
                } else {
                    of.body.origin.x - (r.origin.x + r.size.width)
                };
                gap.max(Abs::zero())
            }),
            margin_outer: of.margin_column.is_some_and(|c| c.outer),
            grid: of.grid,
            note_grid: of.note_grid,
            outer_right: !of.inner_right,
            ends_spread: self.keeps_spreads && spread::ends_spread(n),
        }
    }

    /// The flows, when layout ends.
    pub(super) fn into_flows(self) -> Flows<'a> {
        self.flows
    }
}

/// The name of the master the leaf a page starts at asks for: the last
/// leaf's for pages of notes after the end of the flow.
pub(super) fn master_at(flow: &Flow, item: usize) -> Option<&EcoString> {
    let items = &flow.items;
    let item = items.get(item).or(items.last());
    item.and_then(|item| item.master())
}

/// The master of each page (SPEC §7.1): of the name the leaf it starts at
/// asks for, as `page:first`, `page:left` and `page:right` style it,
/// mirrored on a left-hand page of a two-sided document (D-77-1). Pages
/// count from 1, so the first is a right-hand page.
pub(super) struct Masters<'a> {
    styled: &'a Styled,
    props: &'a Properties,
    /// The master of each page, where a test sets it ([`Regions::master`]).
    chosen: Option<&'a dyn Fn(usize) -> PageMaster>,
    /// Whether the pages are those of a deck.
    deck: bool,
    two_sided: bool,
    /// The masters made so far, by name, whether for the first page, and
    /// whether for a left-hand page.
    made: HashMap<(Option<EcoString>, bool, bool), PageMaster>,
}

impl<'a> Masters<'a> {
    fn new(input: &'a Input<'_>, regions: Regions<'a>) -> Self {
        Self {
            styled: input.styled,
            props: input.props,
            chosen: regions.master,
            deck: input.deck.is_some(),
            two_sided: spread::in_spreads(&input.styled.page, input.props),
            made: HashMap::new(),
        }
    }

    /// The master of the page.
    pub(super) fn of(&mut self, furniture: &Furniture) -> PageMaster {
        if let Some(chosen) = self.chosen {
            return chosen(furniture.number - 1);
        }
        let (styled, props) = (self.styled, self.props);
        let (first, left) = (furniture.first(), furniture.left());
        let mirrored = self.two_sided && left;
        let key = (furniture.master.clone(), first, left);
        *self.made.entry(key).or_insert_with(|| {
            let style = styled.master(furniture.master.as_deref(), first, left);
            let master = PageMaster {
                background: style.background,
                body_area: style.body_area,
                ..PageMaster::of(&style.page, props)
            };
            if mirrored { master.mirrored() } else { master }
        })
    }

    /// The styles of its master.
    pub(super) fn style(&self, furniture: &Furniture) -> &'a MasterStyle {
        let name = furniture.master.as_deref();
        (self.styled).master(name, furniture.first(), furniture.left())
    }

    /// Whether the pages of a master are broken by looking at the pages after
    /// them (`page-breaks`, SPEC §7.1), which its first and left-hand pages
    /// do not change.
    pub(super) fn looks_ahead(&self, name: Option<&EcoString>) -> bool {
        let page = &(self.styled.master(name.map(|n| n.as_str()), false, false)).page;
        !matches!(
            self.value(page, "page-breaks"),
            Some(Value::Keyword(word)) if word.as_str() == "forward"
        )
    }

    /// The `page-numbering` of a page of style `page` (D-881-1), `None` for
    /// one without a number. A deck's pages show the numbers of their slides,
    /// so each has its place.
    pub(super) fn numbering(&self, page: &ComputedStyle) -> Option<EcoString> {
        if self.deck {
            return Some("1".into());
        }
        match self.value(page, "page-numbering") {
            Some(Value::None) => None,
            Some(Value::Str(pattern)) => Some(pattern.clone()),
            _ => Some("1".into()),
        }
    }

    /// What the count of the document's pages is a multiple of
    /// (`page-count-multiple`).
    pub(super) fn count_multiple(&self) -> usize {
        match self.value(&self.styled.page, "page-count-multiple") {
            Some(Value::Int(n @ (2 | 4))) => *n as usize,
            _ => 1,
        }
    }

    /// What a page of style `page` gives its floats (SPEC §7.5): shares of
    /// the body between 0 and 1, and a count of top floats.
    fn limits(&self, page: &ComputedStyle) -> Limits {
        let ratio = |name: &str, default: f64| match self.value(page, name) {
            Some(Value::Ratio(r)) if r.get().is_finite() => r.get().clamp(0.0, 1.0),
            _ => default,
        };
        Limits {
            area: ratio("float-area-max", Limits::DEFAULT.area),
            text: ratio("text-area-min", Limits::DEFAULT.text),
            top: match self.value(page, "max-floats-top") {
                Some(Value::Int(n)) => usize::try_from(*n).unwrap_or(0),
                _ => Limits::DEFAULT.top,
            },
        }
    }

    fn value<'s>(&'s self, page: &'s ComputedStyle, name: &str) -> Option<&'s Value> {
        page.value(self.props, builtin(self.props, name))
    }
}

/// The flow of the text in a body of each size its pages' masters have, the
/// default master's first: tables, measured spaces and `min-height` laid out
/// in that body (SPEC §7.1). Lines broken at another width are kept with
/// their flow.
pub(super) struct Flows<'a> {
    text: &'a Text,
    lines: &'a Lines,
    props: &'a Properties,
    fonts: &'a crate::fonts::Fonts,
    caches: Caches<'a>,
    sizes: Sizes<'a>,
    /// The width of the default master's body, which `lines` are broken at.
    width: Abs,
    /// The page style of each master, which may open a layout container for
    /// the body (SPEC §3.3, #1120): a later page's, on the right.
    page_styles: Vec<(Option<EcoString>, ComputedStyle)>,
    /// Each master as it is on every page it may style.
    masters: Vec<PageMaster>,
    /// The flows built so far, by the size of their body.
    pub(super) all: Vec<(Size, Rc<Flow>)>,
    /// The lines broken at each width other than the default master's, kept
    /// for the reports of `pages` (#690).
    pub(super) brokens: Vec<(Abs, Broken)>,
}

impl<'a> Flows<'a> {
    fn new(
        input: &'a Input<'_>,
        caches: Caches<'a>,
        regions: Regions<'a>,
        check: &mut dyn FnMut(),
    ) -> Self {
        let (styled, props, lines) = (input.styled, input.props, input.lines);
        let mut page_styles = vec![(None, styled.master(None, false, false).page.clone())];
        for m in styled.masters.iter().filter(|m| m.name.is_some()) {
            if !page_styles.iter().any(|(n, _)| *n == m.name) {
                let page = styled.master(m.name.as_deref(), false, false).page.clone();
                page_styles.push((m.name.clone(), page));
            }
        }
        let two_sided = spread::in_spreads(&styled.page, props);
        let mut masters = Vec::new();
        for (name, _) in &page_styles {
            for (first, left) in [(true, false), (false, false), (true, true), (false, true)] {
                let style = styled.master(name.as_deref(), first, left);
                let of = PageMaster::of(&style.page, props);
                masters.push(match two_sided && left {
                    true => of.mirrored(),
                    false => of,
                });
            }
        }
        let mut flows = Self {
            text: input.text,
            lines,
            props,
            fonts: input.fonts,
            caches,
            sizes: Sizes {
                inline: regions.object,
                block: regions.block,
                maths: &lines.maths,
            },
            width: input.master.body.size.width,
            page_styles,
            masters,
            all: Vec::new(),
            brokens: Vec::new(),
        };
        flows.of(input.master.body.size, check);
        flows
    }

    fn get(&self, at: usize) -> &Flow {
        &self.all[at].1
    }

    /// The index of the flow in a body of size `size`, built where no page
    /// had one of that size so far.
    fn of(&mut self, size: Size, check: &mut dyn FnMut()) -> usize {
        if let Some(at) = self.all.iter().position(|(s, _)| *s == size) {
            return at;
        }
        if size.width != self.width && !self.brokens.iter().any(|(w, _)| *w == size.width) {
            let broken = lines_at(
                self.text,
                self.props,
                self.fonts,
                self.lines.maths.clone(),
                self.caches.cache,
                self.caches.containers,
                size.width,
                GridRegions::Pages,
                &mut *check,
            );
            self.brokens.push((size.width, broken));
        }
        let lines = match self.brokens.iter().find(|(w, _)| *w == size.width) {
            Some((_, broken)) => &broken.lines,
            None => self.lines,
        };
        let flow = Flow::new(
            self.text,
            self.caches,
            &lines.paragraphs,
            &lines.slots,
            self.props,
            self.fonts,
            size.width,
            size.height,
            self.sizes,
            &lines.grids,
            &self.page_styles,
            self.settings(size.width),
            NoteWidths::of(&self.masters, size.width),
            check,
        );
        self.all.push((size, Rc::new(flow)));
        self.all.len() - 1
    }

    /// The margin columns of the pages whose body is `width` wide, as a
    /// flow's is, which blocks with `extend` take in (SPEC §7.1, D-851-1).
    fn settings(&self, width: Abs) -> EcoVec<Setting> {
        let mut out: EcoVec<Setting> = EcoVec::new();
        for of in &self.masters {
            let setting = Setting::of(of).filter(|_| of.body.size.width == width);
            out.extend(setting.filter(|s| !out.contains(s)));
        }
        out
    }
}
