//! The placeholders of slide masters and layouts: their styles and
//! frames, and what fills them.

use std::collections::HashMap;

use ecow::EcoString;
use folio_component::{Abs, Location, Value};
use folio_core::db::{Build, Db};
use folio_core::pipeline::slides::{SlideLayout, SlideMaster};
use folio_core::style::{Properties, compute};
use folio_core::text::{TextBlock, TextFlow};
use folio_ooxml::deck::{
    AreaPlaceholder, Color, Deck, Frame, Layout, LayoutPlaceholder, PlaceholderKind, TextStyle,
};

use super::fit::{INSET_X, INSET_Y};
use super::grid;
use super::seat::anchor;
use super::styles::{rgb_color, values_style};
use crate::office_shapes::emu;

/// The first part of a template, in a block or what it holds, whose style
/// makes it a slide's title (`slide-role: title`): a title set by an
/// element's template, as the exam's question on slides sets "Question 1
/// (6 marks)" (SPEC §13.1).
pub(super) fn title_part<'b>(block: &'b TextBlock, props: &Properties) -> Option<&'b TextBlock> {
    let is_title = block.part.is_some()
        && matches!(
            block.style.value(props, props.builtin("slide-role")),
            Some(Value::Keyword(k)) if k.as_str() == "title"
        );
    if is_title {
        return Some(block);
    }
    // The block's own template parts, not the elements it holds.
    block.children.iter().find_map(|child| match child {
        TextFlow::Block(inner) if inner.part.is_some() => title_part(inner, props),
        _ => None,
    })
}

/// The values of a placeholder's declarations, computed at the document's
/// font size.
fn placeholder_values(
    props: &Properties,
    master: &SlideMaster,
    name: &str,
    size: Abs,
) -> HashMap<String, Value> {
    let declarations = master.placeholder(name).into_iter();
    declarations
        .flat_map(|placeholder| &placeholder.declarations)
        .filter_map(|decl| {
            let v = compute(decl.value.declared()?, size).ok()?;
            Some((props.get(decl.prop).name.name.to_string(), v))
        })
        .collect()
}

/// The text style those values make.
pub(super) fn placeholder_style(
    props: &Properties,
    master: &SlideMaster,
    name: &str,
    size: Abs,
) -> TextStyle {
    let values = placeholder_values(props, master, name, size);
    values_style(&|name| values.get(name).cloned())
}

/// The alignment a placeholder declares, if any.
pub(super) fn placeholder_align(
    props: &Properties,
    master: &SlideMaster,
    name: &str,
    size: Abs,
) -> Option<folio_ooxml::deck::Align> {
    let values = placeholder_values(props, master, name, size);
    let align = values.get("align")?;
    Some(grid::align_of(align).unwrap_or(folio_ooxml::deck::Align::Start))
}

/// The master's `background`, where it is a colour.
pub(super) fn background(master: &SlideMaster) -> Option<Color> {
    master.background().map(rgb_color)
}

/// The frames of the title and the body on the slides of each of `masters`,
/// in a deck that declares no layout: inside the margins of the page Folio
/// lays such a slide out on, the text of both starting and ending at the
/// margins across the slide, as its page sets it and what layout places
/// (#1812). They share the page's body as PowerPoint's own share a slide
/// with its margins, the body above the footer where the deck has one.
pub(super) fn margin_frames(
    db: &dyn Db,
    build: Build<'_>,
    masters: impl Iterator<Item = Option<usize>>,
    (size, scale): ((i64, i64), (f64, f64)),
    footer: bool,
) -> Vec<[Frame; 2]> {
    let Some(styled) = folio_core::style::styles(db, build).as_ref() else {
        return Vec::new();
    };
    let props = &*styled.properties;
    let styles = folio_core::style::slide_masters(db, build);
    // Above PowerPoint's footer placeholders, where the deck has them.
    let end = match footer {
        true => size.1 * 37 / 40,
        false => size.1,
    };
    masters
        .map(|master| {
            let name = folio_core::pipeline::slides::master_name(master, None, false);
            let page = styles
                .iter()
                .find(|s| s.name.as_ref() == Some(&name) && !s.first && !s.left)
                .map(|s| folio_core::layout::PageMaster::of(&s.page, props).body);
            let Some(body) = page else {
                return [PlaceholderKind::Title, PlaceholderKind::Body]
                    .map(|kind| default_frame(size, &kind));
            };
            let across = |v: Abs| (emu(v) as f64 * scale.0).round() as i64;
            let down = |v: Abs| (emu(v) as f64 * scale.1).round() as i64;
            let x = across(body.origin.x) - INSET_X;
            let right = across(body.origin.x + body.size.width) + INSET_X;
            let top = down(body.origin.y);
            let height = down(body.size.height);
            // A stretch of the page's body, in thousandths of it.
            let part = |from: i64, to: i64| {
                let y = top + height * from / 1000 - INSET_Y;
                let foot = (top + height * to / 1000 + INSET_Y).min(end);
                Frame {
                    x,
                    y,
                    width: right - x,
                    height: (foot - y).max(1),
                }
            };
            [part(0, 210), part(240, 1000)]
        })
        .collect()
}

/// The body area of a slide whose layout gives none: PowerPoint's.
pub(super) fn default_body(size: (i64, i64)) -> Frame {
    default_frame(size, &PlaceholderKind::Body)
}

/// Where PowerPoint's default layout puts a placeholder of a kind.
pub(super) fn default_frame(size: (i64, i64), kind: &PlaceholderKind) -> Frame {
    Deck {
        size,
        ..Deck::default()
    }
    .default_frame(kind)
}

/// Where an area of a layout is on a slide of `size`.
pub(super) fn frame_of_area(area: &folio_core::pipeline::slides::Area, size: (i64, i64)) -> Frame {
    let fraction = |s: f64, side: i64| (s * side as f64).round() as i64;
    Frame {
        x: fraction(area.x.get(), size.0),
        y: fraction(area.y.get(), size.1),
        width: fraction(area.width.get(), size.0),
        height: fraction(area.height.get(), size.1),
    }
}

/// The text box whose text is on the edges of `area`: the area and
/// PowerPoint's insets around it, past the slide's edge where the area is at
/// it (D-1903-1).
fn text_box(area: Frame) -> Frame {
    Frame {
        x: area.x - INSET_X,
        y: area.y - INSET_Y,
        width: area.width + 2 * INSET_X,
        height: area.height + 2 * INSET_Y,
    }
}

/// The text box of the area `name` of a layout, if the layout has it.
pub(super) fn area_frame(layout: &SlideLayout, name: &str, size: (i64, i64)) -> Option<Frame> {
    let area = layout.area(name)?;
    Some(text_box(frame_of_area(area, size)))
}

/// The placeholder each area of a slide's layout fills, and its frame (SPEC
/// §11.3, D-1640-3), without `title`, `body` and `picture`, which have
/// placeholders of their own: on Folio's own layouts (`made`) the area's;
/// on a template's, by name and then by type, `body` saying whether the
/// slide's body takes one.
pub(super) fn area_places(
    template: Option<(
        &folio_ooxml::template::Template,
        &folio_ooxml::template::TemplateLayout,
    )>,
    made: Option<&Layout>,
    sheet: Option<&SlideLayout>,
    body: bool,
) -> HashMap<String, (AreaPlaceholder, Frame)> {
    let mut names: Vec<&str> = Vec::new();
    for area in sheet.iter().flat_map(|l| &l.areas) {
        let name = area.name.as_str();
        if !matches!(name, "title" | "body" | "picture") && !names.contains(&name) {
            names.push(name);
        }
    }
    let found: Vec<Option<(AreaPlaceholder, Frame)>> = match template {
        Some((read, layout)) => read
            .areas(layout, &names, body)
            .into_iter()
            .map(|found| {
                let (ph, frame) = found?;
                let placeholder = AreaPlaceholder {
                    kind: ph.kind.clone(),
                    idx: ph.idx,
                };
                Some((placeholder, frame))
            })
            .collect(),
        None => names.iter().map(|name| made?.area(name)).collect(),
    };
    names
        .into_iter()
        .zip(found)
        .filter_map(|(name, found)| Some((name.to_owned(), found?)))
        .collect()
}

/// Notes that a block and what it holds stand in `area`, over what is noted
/// of an area around it.
pub(super) fn stand_in(block: &TextBlock, area: usize, within: &mut HashMap<Location, usize>) {
    within.insert(block.location, area);
    for child in &block.children {
        if let TextFlow::Block(child) = child {
            stand_in(child, area, within);
        }
    }
}

/// The deck's layouts from the stylesheets', the last definition of each
/// name winning, in the order each name first appears, and where each
/// name is.
pub(super) fn layouts(
    sheet: &[SlideLayout],
    size: (i64, i64),
) -> (Vec<Layout>, HashMap<EcoString, usize>) {
    let mut index: HashMap<EcoString, usize> = HashMap::new();
    let mut out: Vec<Layout> = Vec::new();
    for layout in sheet {
        let placeholders = layout
            .areas
            .iter()
            .map(|area| {
                let kind = match area.name.as_str() {
                    "title" => PlaceholderKind::Title,
                    "body" => PlaceholderKind::Body,
                    "picture" => PlaceholderKind::Picture,
                    other => PlaceholderKind::Other(other.to_owned()),
                };
                let frame = frame_of_area(area, size);
                LayoutPlaceholder {
                    shape: None,
                    align: None,
                    // A picture fills its placeholder; text stands inside
                    // PowerPoint's insets.
                    frame: match kind {
                        PlaceholderKind::Picture => frame,
                        _ => text_box(frame),
                    },
                    anchor: area.align.and_then(anchor),
                    kind,
                }
            })
            .collect();
        let made = Layout {
            name: layout.name.to_string(),
            placeholders,
        };
        match index.get(&layout.name) {
            Some(&i) => out[i] = made,
            None => {
                index.insert(layout.name.clone(), out.len());
                out.push(made);
            }
        }
    }
    (out, index)
}
