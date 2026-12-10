//! Properties of the column set's balancing (SPEC §13.2, #1125), on a
//! model flow of lines of given heights that a fake core breaks between
//! any two lines: balanced columns never exceed the height chosen, keep
//! the material in order, use no more columns than given, and a set that
//! fits its region filled in order still fits it balanced.

use ecow::EcoVec;
use folio_component::{
    Abs, ChildFlow, Component, ContainerResult, FlowPiece, FlowPosition, Fragment, FragmentItem,
    IntrinsicSizes, LayoutCx, Location, Point, Regions, Size, SourceRef, Value,
};
use folio_component_multicol::Multicol;
use proptest::prelude::*;

/// A flow of lines, each `heights[i]` tall, broken between any two, with
/// the properties of the set's element.
struct Model {
    heights: Vec<f64>,
    fill: Option<Value>,
    calls: usize,
    /// The breaks that cost something, by the index of the line after
    /// them, and `balance-weight`.
    costly: Vec<(usize, f64)>,
    weight: Option<Value>,
    /// The leading between lines, which the line heights the model reports
    /// leave out, as the core's do.
    leading: f64,
}

/// The index of the line a position stands at.
fn index(at: Option<&FlowPosition>) -> usize {
    at.map_or(0, |p| p.code[0] as usize)
}

impl LayoutCx for Model {
    fn flow_into(
        &mut self,
        _flow: &ChildFlow,
        from: Option<&FlowPosition>,
        size: Size,
        force: bool,
    ) -> FlowPiece {
        self.calls += 1;
        let start = index(from);
        let mut used = 0.0;
        let mut end = start;
        while end < self.heights.len()
            && (used + self.heights[end] <= size.height.to_pt() + 1e-9 || (force && end == start))
        {
            used += self.heights[end];
            end += 1;
        }
        let mut fragment = Fragment::new(Size::new(size.width, Abs::pt(used)));
        // Each line a group of its own, tagged by its index in `instance`.
        let mut y = 0.0;
        for i in start..end {
            let mut line = Fragment::new(Size::new(size.width, Abs::pt(self.heights[i])));
            line.instance = i as u64 + 1;
            fragment.push_fragment(Point::new(Abs::zero(), Abs::pt(y)), line);
            y += self.heights[i];
        }
        let next =
            (end < self.heights.len()).then(|| FlowPosition::new(EcoVec::from([end as u64])));
        let cost = self
            .costly
            .iter()
            .find(|(at, _)| *at == end && end < self.heights.len())
            .map_or(0.0, |(_, c)| *c);
        let last = if end > start {
            self.heights[end - 1]
        } else {
            0.0
        };
        FlowPiece::new(fragment, next, end == start && start < self.heights.len())
            .with_break(cost, Abs::pt(last))
    }

    fn measure(&mut self, _flow: &ChildFlow) -> IntrinsicSizes {
        IntrinsicSizes::default()
    }

    fn value(&self, _flow: &ChildFlow, property: &str) -> Option<Value> {
        match property {
            "column-gap" => Some(Value::Length(Abs::pt(10.0))),
            "column-fill" => self.fill.clone(),
            "font-size" => Some(Value::Length(Abs::pt(10.0))),
            "balance-weight" => self.weight.clone(),
            "leading" => Some(Value::Length(Abs::pt(self.leading))),
            _ => None,
        }
    }
}

/// The lines a set's fragment holds, by index, in reading order (column
/// by column), with each column's x and height.
fn columns(fragment: &Fragment) -> Vec<(Abs, Abs, Vec<u64>)> {
    let mut out = Vec::new();
    for (pos, item) in fragment.items.iter() {
        if let FragmentItem::Group(column) = item {
            let lines = column
                .items
                .iter()
                .filter_map(|(_, item)| match item {
                    FragmentItem::Group(line) => Some(line.instance),
                    _ => None,
                })
                .collect();
            out.push((pos.x, column.size.height, lines));
        }
    }
    out
}

fn flow(count: i64) -> ChildFlow {
    let location = Location {
        source: SourceRef(1),
        instance: 0,
    };
    ChildFlow::new(location, Value::Int(count), 0)
}

fn lay_out(model: &mut Model, count: i64, region: f64, grid: Option<f64>) -> ContainerResult {
    let multicol = Multicol::new();
    let set = multicol.layout_container("column-set").unwrap();
    let mut regions = Regions::new(
        Size::new(Abs::pt(300.0), Abs::pt(region)),
        Abs::pt(region),
        true,
    );
    if let Some(step) = grid {
        regions = regions.with_grid(Abs::pt(step), Abs::zero());
    }
    set.layout(&flow(count), &regions, None, model)
}

proptest! {
    #![proptest_config(ProptestConfig::with_cases(256))]

    #[test]
    fn balanced_columns_keep_their_material_in_order_within_the_height(
        heights in prop::collection::vec(prop_oneof![3 => Just(12.0), 1 => 1.0..60.0f64], 1..80),
        count in 1i64..6,
        region in 100.0..900.0f64,
        grid in prop::option::of(Just(12.0)),
    ) {
        let mut model = Model { heights: heights.clone(), fill: None, calls: 0, costly: vec![], weight: None, leading: 0.0 };
        let result = lay_out(&mut model, count, region, grid);
        let fragment = match &result {
            ContainerResult::Done(fragment) => fragment,
            ContainerResult::Break { fragment, .. } => fragment,
            other => return Err(TestCaseError::fail(format!("{other:?}"))),
        };
        let found = columns(fragment);
        // Never more columns than given.
        prop_assert!(found.len() as i64 <= count);
        // No column taller than the set, and the set no taller than the
        // region unless one line alone is taller.
        let tallest_line = heights.iter().cloned().fold(0.0, f64::max);
        for (_, height, _) in &found {
            prop_assert!(*height <= fragment.size.height + Abs::pt(1e-6));
        }
        prop_assert!(
            fragment.size.height.to_pt() <= region.max(tallest_line) + 1e-6,
            "{:?} in {region}", fragment.size.height
        );
        // The material in order, each line once, from the first.
        let lines: Vec<u64> = found.iter().flat_map(|(_, _, l)| l.iter().copied()).collect();
        let expected: Vec<u64> = (1..=lines.len() as u64).collect();
        prop_assert_eq!(&lines, &expected);
        // Columns left to right.
        prop_assert!(found.windows(2).all(|w| w[0].0 < w[1].0));
        // A set that fits filled in order fits balanced, whole.
        let mut ordered = Model {
            heights: heights.clone(),
            fill: Some(Value::Auto),
            calls: 0,
            costly: vec![],
            weight: None,
            leading: 0.0,
        };
        if let ContainerResult::Done(_) = lay_out(&mut ordered, count, region, grid) {
            prop_assert!(matches!(result, ContainerResult::Done(_)));
            prop_assert_eq!(lines.len(), heights.len());
        }
        // Balancing tries a bounded number of layouts.
        prop_assert!(model.calls <= (count as usize) * 18);
    }

    #[test]
    fn a_balanced_set_is_no_taller_than_filled_in_order(
        heights in prop::collection::vec(1.0..40.0f64, 1..60),
        count in 2i64..5,
    ) {
        let mut balanced = Model { heights: heights.clone(), fill: None, calls: 0, costly: vec![], weight: None, leading: 0.0 };
        let mut ordered = Model { heights, fill: Some(Value::Auto), calls: 0, costly: vec![], weight: None, leading: 0.0 };
        if let (ContainerResult::Done(b), ContainerResult::Done(o)) = (
            lay_out(&mut balanced, count, 2000.0, None),
            lay_out(&mut ordered, count, 2000.0, None),
        ) {
            prop_assert!(b.size.height <= o.size.height);
            // Within half a point and the tallest line of the even share.
            let total: f64 = balanced.heights.iter().sum();
            let tallest = balanced.heights.iter().cloned().fold(0.0, f64::max);
            prop_assert!(b.size.height.to_pt() <= total / count as f64 + tallest + 0.5 + 1e-6);
        }
    }
}

#[test]
fn even_lines_balance_into_equal_columns() {
    let mut model = Model {
        heights: vec![12.0; 30],
        fill: None,
        calls: 0,
        costly: vec![],
        weight: None,
        leading: 0.0,
    };
    let ContainerResult::Done(fragment) = lay_out(&mut model, 3, 600.0, None) else {
        panic!("the set ends in its region");
    };
    let found = columns(&fragment);
    assert_eq!(found.len(), 3);
    assert!(
        found.iter().all(|(_, _, lines)| lines.len() == 10),
        "{found:?}"
    );
    assert_eq!(fragment.size.height, Abs::pt(120.0));
}

#[test]
fn filled_in_order_the_first_column_takes_the_region() {
    let mut model = Model {
        heights: vec![12.0; 30],
        fill: Some(Value::Auto),
        calls: 0,
        costly: vec![],
        weight: None,
        leading: 0.0,
    };
    let ContainerResult::Done(fragment) = lay_out(&mut model, 3, 240.0, None) else {
        panic!("the set ends in its region");
    };
    let found = columns(&fragment);
    assert_eq!(
        found.iter().map(|c| c.2.len()).collect::<Vec<_>>(),
        [20, 10]
    );
}

/// Ten equal lines in two columns, whose even break, after the fifth
/// line, costs as a widow does: by default the balancer takes a column a
/// line taller to break where it costs nothing, and with a `balance-weight`
/// above the widow's cost it keeps the columns even (D-1125-1).
#[test]
fn a_costly_break_is_traded_against_a_line_of_height_by_balance_weight() {
    // Lines 12pt apart: 9pt of text and 3pt of leading, which the line
    // heights the core reports leave out.
    for leading in [0.0, 3.0] {
        let lay = |weight: Option<Value>| {
            let mut model = Model {
                heights: vec![12.0; 10],
                fill: None,
                calls: 0,
                costly: vec![(5, 150.0)],
                weight,
                leading,
            };
            let ContainerResult::Done(fragment) = lay_out(&mut model, 2, 600.0, None) else {
                panic!("the set ends in its region");
            };
            columns(&fragment)
                .iter()
                .map(|c| c.2.len())
                .collect::<Vec<_>>()
        };
        assert_eq!(lay(None), [6, 4], "leading {leading}");
        assert_eq!(lay(Some(Value::Int(1000))), [5, 5], "leading {leading}");
    }
}
