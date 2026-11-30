//! Laying out a layout container's leaf in a region (SPEC §3.3): the
//! container is called with the space left on the page, and lays its child
//! flow out through the core's [`LayoutCx`], which breaks the child flow as
//! the page builder breaks a page.

use ecow::EcoVec;
use folio_component::{
    Abs, ChildFlow, ContainerResult, ContainerState, FlowPiece, FlowPosition, Fragment,
    IntrinsicSizes, LayoutCx, Point, Regions, Size, Value,
};

use super::super::container::{ContainerLeaf, Containers};
use super::super::flow::Caches;
use super::run::{PageRequest, layout_page};
use super::{CellAt, State};

/// The data of a [`ContainerState`] that the core gives a container that
/// failed to place anything in a fresh region: the core lays the rest of
/// its flow out itself, as one column, from the state's only position.
const FALLBACK: i64 = i64::MIN;

/// A container's part in a region.
#[derive(Debug, Clone)]
pub(in crate::layout) struct Laid {
    /// What it places, as wide as the element's content box in the region.
    pub(in crate::layout) fragment: Fragment,
    /// Where it continues in the next region, where it breaks.
    pub(in crate::layout) resume: Option<ContainerState>,
    /// Whether the container placed nothing in a fresh region, or made no
    /// progress there, so that the core laid its flow out instead.
    pub(in crate::layout) failed: bool,
    /// Whether footnotes anchored in it were carried past the region it
    /// set them in, which containers cannot continue yet.
    pub(in crate::layout) notes_lost: bool,
}

/// Lays out `leaf` from `resume` (its start when `None`) in a region
/// `width` wide with `room` left in it and fresh regions `full` high after
/// it; `must` for a fresh region, which the container must place something
/// in. `None` where nothing fits in a region that is not fresh: the leaf
/// moves to the next. A container that places nothing in a fresh region,
/// or breaks without moving on, is a conformance failure: the core lays its
/// flow out itself from there, so that layout always ends (SPEC §3.3).
#[allow(clippy::too_many_arguments)]
pub(in crate::layout) fn lay_container(
    leaf: &ContainerLeaf,
    caches: Caches<'_>,
    width: Abs,
    room: Abs,
    full: Abs,
    must: bool,
    resume: Option<&ContainerState>,
) -> Option<Laid> {
    let containers = caches.containers;
    let mut cx = Cx {
        leaf,
        caches,
        containers,
        notes_lost: false,
    };
    let flow = ChildFlow::new(leaf.location, leaf.trigger.clone(), 0);
    let room = room.max(Abs::zero());
    if let Some(state) = resume.filter(|s| s.data.as_slice() == [FALLBACK]) {
        let from = state.positions.first();
        return Some(fallback(&mut cx, &flow, from, Size::new(width, room)));
    }
    let Some(container) = containers.get(leaf.index) else {
        // A container its component does not give: laid out as one column.
        return Some(fallback(&mut cx, &flow, None, Size::new(width, room)));
    };
    let regions = Regions::new(Size::new(width, room), full, must);
    let result = container.layout(&flow, &regions, resume, &mut cx);
    let laid = match result {
        ContainerResult::Done(fragment) => Laid {
            fragment,
            resume: None,
            failed: false,
            notes_lost: cx.notes_lost,
        },
        ContainerResult::Break {
            fragment,
            resume: next,
        } if !must || Some(&next) != resume => Laid {
            fragment,
            resume: Some(next),
            failed: false,
            notes_lost: cx.notes_lost,
        },
        _ if !must => return None,
        _ => {
            // Nothing placed, or no progress, in a fresh region: the core
            // continues from where the container stood.
            let from = resume
                .filter(|s| s.positions.len() == 1)
                .and_then(|s| s.positions.first());
            let mut laid = fallback(&mut cx, &flow, from, Size::new(width, room));
            laid.failed = true;
            laid
        }
    };
    Some(laid)
}

/// The core's layout of a container's flow from `from` as one column in a
/// region of `size`, taking at least its first line or block.
fn fallback(cx: &mut Cx<'_>, flow: &ChildFlow, from: Option<&FlowPosition>, size: Size) -> Laid {
    let piece = cx.flow_into(flow, from, size, true);
    Laid {
        fragment: piece.fragment,
        resume: piece
            .next
            .map(|next| ContainerState::new(EcoVec::from([next]), EcoVec::from([FALLBACK]))),
        failed: false,
        notes_lost: cx.notes_lost,
    }
}

/// The core's services to a container laying out one leaf.
struct Cx<'a> {
    leaf: &'a ContainerLeaf,
    caches: Caches<'a>,
    containers: &'a Containers,
    notes_lost: bool,
}

impl LayoutCx for Cx<'_> {
    fn flow_into(
        &mut self,
        _flow: &ChildFlow,
        from: Option<&FlowPosition>,
        size: Size,
        force: bool,
    ) -> FlowPiece {
        let leaf = self.leaf;
        let flow = &leaf.flow;
        let state = from.map_or(State::START, |p| decode(p, flow.items.len()));
        if state.item >= flow.items.len() {
            return FlowPiece::new(
                Fragment::new(Size::new(size.width, Abs::zero())),
                None,
                true,
            );
        }
        // The child flow was built in a body `body` wide, the content box
        // `width` wide in it: a region as much wider as the column is than
        // the content box makes its blocks and lines the column's width.
        let width = (size.width + (leaf.body - leaf.width)).max(Abs::zero());
        let page = PageRequest {
            flow,
            caches: self.caches,
            region: Size::new(width, size.height),
            state: state.clone(),
            queue: &[],
            width,
            body: leaf.body,
            reserve: None,
        };
        let (out, _, _) = layout_page(&page);
        if out.overflow.is_some() && !force {
            return FlowPiece::new(
                Fragment::new(Size::new(size.width, Abs::zero())),
                from.cloned(),
                true,
            );
        }
        if !out.queue.is_empty() {
            self.notes_lost = true;
        }
        let mut next = out.next;
        next.item += state.item;
        let next = (next.item < flow.items.len()).then(|| encode(&next));
        // The column's content, from the left of the content box.
        let inner = out.fragment;
        let mut fragment = Fragment::new(Size::new(size.width, out.used));
        fragment.first_baseline = inner.first_baseline;
        fragment.last_baseline = inner.last_baseline;
        fragment.push_fragment(Point::new(-leaf.x, Abs::zero()), inner);
        FlowPiece::new(fragment, next, false)
    }

    fn measure(&mut self, _flow: &ChildFlow) -> IntrinsicSizes {
        // The width the content was built for, until containers are sized
        // inside `auto` tracks (SPEC §7.4).
        IntrinsicSizes::new(self.leaf.width, self.leaf.width)
    }

    fn value(&self, _flow: &ChildFlow, property: &str) -> Option<Value> {
        self.containers.value(self.leaf, property)
    }
}

/// A state of the child flow as a position a container keeps: its leaf,
/// line and width, then each cell of a band it starts inside, then the
/// state of a container nested in it.
fn encode(state: &State) -> FlowPosition {
    let mut code = EcoVec::new();
    encode_into(state, &mut code);
    FlowPosition::new(code)
}

fn encode_into(state: &State, code: &mut EcoVec<u64>) {
    code.push(state.item as u64);
    code.push(state.line as u64);
    code.push(state.width.to_pt().to_bits());
    code.push(state.band.len() as u64);
    for cell in &state.band {
        code.push(cell.wait.to_pt().to_bits());
        encode_into(&cell.state, code);
    }
    match &state.container {
        None => code.push(0),
        Some(inner) => {
            code.push(1);
            code.push(inner.positions.len() as u64);
            for position in &inner.positions {
                code.push(position.code.len() as u64);
                code.extend(position.code.iter().copied());
            }
            code.push(inner.data.len() as u64);
            code.extend(inner.data.iter().map(|&d| d as u64));
        }
    }
}

/// The state a position encodes, or the end of a flow of `len` leaves
/// where it encodes none, as a position a container made up would.
fn decode(position: &FlowPosition, len: usize) -> State {
    let mut code = position.code.iter().copied();
    decode_from(&mut code).unwrap_or(State::end(len))
}

fn decode_from(code: &mut impl Iterator<Item = u64>) -> Option<State> {
    let item = usize::try_from(code.next()?).ok()?;
    let line = usize::try_from(code.next()?).ok()?;
    let width = Abs::pt(f64::from_bits(code.next()?));
    let cells = code.next()?;
    let mut band = EcoVec::new();
    for _ in 0..cells.min(1 << 16) {
        let wait = Abs::pt(f64::from_bits(code.next()?));
        let state = decode_from(code)?;
        band.push(CellAt { state, wait });
    }
    let container = match code.next()? {
        0 => None,
        _ => {
            let mut positions = EcoVec::new();
            for _ in 0..code.next()?.min(1 << 16) {
                let len = code.next()?.min(1 << 20);
                let mut inner = EcoVec::new();
                for _ in 0..len {
                    inner.push(code.next()?);
                }
                positions.push(FlowPosition::new(inner));
            }
            let mut data = EcoVec::new();
            for _ in 0..code.next()?.min(1 << 16) {
                data.push(code.next()? as i64);
            }
            Some(ContainerState::new(positions, data))
        }
    };
    (width.is_finite()).then_some(State {
        item,
        line,
        width,
        band,
        container,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn positions_round_trip() {
        let inner = State {
            item: 2,
            line: 1,
            width: Abs::pt(120.5),
            band: EcoVec::new(),
            container: Some(ContainerState::new(
                EcoVec::from([FlowPosition::new(EcoVec::from([4, 5]))]),
                EcoVec::from([-3]),
            )),
        };
        let state = State {
            item: 7,
            line: 0,
            width: Abs::zero(),
            band: EcoVec::from([CellAt {
                state: inner,
                wait: Abs::pt(3.0),
            }]),
            container: None,
        };
        assert_eq!(decode(&encode(&state), 9), state);
        assert_eq!(
            decode(&FlowPosition::new(EcoVec::from([1])), 9),
            State::end(9)
        );
    }
}
