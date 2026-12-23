//! Frames around display formulas and ruled lines in Word (SPEC §11.2,
//! D-1767-1, D-1893-1). Word
//! draws the paragraph frame of a formula on its own line around the column
//! it is centred in, past the frames of the text above and below it, and
//! no alignment, indent or margin of the formula brings it in (measured,
//! #1767). So an element with a border or a background that holds one has
//! them drawn as shapes behind its text, as a backdrop is
//! ([`super::backdrop`]), and its text stays paragraphs, without a frame,
//! set in by its border and padding: at the sides by their indents, above
//! and below by the spaces of the first and the last
//! ([`super::styles`]). The shapes follow Folio's pages, which the export
//! report says of each such element (`from-pages`, D-1241-1). Elements
//! without either keep the frame Word draws.
//!
//! An element with ruled lines of its own (`rule-lines`, §6.3) goes the same
//! way: each line is an empty paragraph whose border is its rule, so none of
//! them can have the element's frame too. Where they are all it shows, as in
//! an answer space, the first line is taller by the border and padding above
//! it, which Word keeps at the top of a page ([`super::body`]).

use folio_component::{Abs, Stroke};
use folio_core::text::{SpaceKind, TextBlock, TextFlow};
use folio_ooxml::docx::{Border, FrameSide, ParagraphBorders, ParagraphFormat};
use folio_ooxml::theme::Rgb;

use super::Cx;
use super::body::{Draft, block_box, stroke_border};
use super::styles::twips;

/// The most space, in points, a side that shapes draw holds off, as no line
/// of Word's is drawn there ([`ParagraphBorders::most_space`]).
///
/// [`ParagraphBorders::most_space`]: folio_ooxml::docx::ParagraphBorders::most_space
const MOST_SPACE: u32 = 1584;

/// Whether shapes behind its text draw the frame of `block`, as
/// [`behind`] or [`ruled`] found.
pub(super) fn drawn(cx: &Cx<'_>, block: &TextBlock) -> bool {
    (cx.drawn).contains_key(&(block.location, block.part.clone()))
}

/// Whether `block` is an answer space with a frame around ruled lines alone,
/// in the body's flow, which shapes behind them draw (D-1893-1).
pub(super) fn ruled(cx: &Cx<'_>, block: &TextBlock) -> bool {
    let space = cx.spaces.get(&(block.location, block.part.clone()));
    let boxed = block_box(cx.props, block);
    space.is_some_and(|s| s.kind == SpaceKind::Sized)
        && boxed.rules.is_some()
        && boxed.min_height <= Abs::zero()
        && (boxed.border != Default::default() || boxed.background.is_some())
        // A part's own grid is none of the shapes'.
        && (block.part.is_none() || block.backdrop.is_none())
        && block.table.is_none()
        && block.run_in.is_none()
        && cx.over.is_empty()
        && cx.exports.is_none_or(|e| e.get(&block.location).is_none())
        && !super::sections::spans(cx, block)
        && !on_shapes(cx, block)
        && !super::rounded::boxed_in(cx, block)
}

/// Whether shapes behind the text of an element around `block`, such as its
/// backdrop, are placed from layout, which finds no box of `block` in it.
fn on_shapes(cx: &Cx<'_>, block: &TextBlock) -> bool {
    (cx.enclosing.iter()).any(|b| !std::ptr::eq(*b, block) && cx.backgrounds.contains(&b.location))
}

/// Whether shapes behind its text draw the frame of `block`: it holds a
/// display formula in the body's flow or has ruled lines of its own, starts
/// and ends with text, a formula or those lines, which take its padding, and
/// Word's frame would be its own alone. Where they do not, as in a cell, a
/// float or a note, in which Word anchors no drawing, the frame stays Word's,
/// broken at the formula, with an export-report entry.
pub(super) fn behind(cx: &Cx<'_>, block: &TextBlock) -> bool {
    if block.part.is_some()
        || block.table.is_some()
        || block.run_in.is_some()
        || cx.shaped.contains(&block.location)
        || cx.spaces.contains_key(&(block.location, None))
        || cx.exports.is_some_and(|e| e.get(&block.location).is_some())
        || !cx.over.is_empty()
    {
        return false;
    }
    let boxed = block_box(cx.props, block);
    let framed = boxed.border != Default::default()
        || boxed.background.is_some()
        || super::backdrop::edges(cx, block).is_some();
    let rules = boxed.rules.is_some();
    framed
        && !boxed.overlay
        && boxed.min_height <= Abs::zero()
        && (rules || holds_display(cx, block))
        && super::templates::bordered(cx, block)
        && !holds_table(cx, block)
        && !holds_backdrop(cx, block)
        && !templated(cx, block)
        && !super::sections::spans(cx, block)
        && !holds_columns(cx, block)
        && !on_shapes(cx, block)
        && !super::rounded::boxed_in(cx, block)
        && match rules {
            // Its lines are the last in it, and all where it holds nothing.
            true if !super::templates::framed_as_block(cx, block) => false,
            true => match edge(cx, block, false) {
                Some(TextFlow::Block(first)) => ends(cx, first, false),
                _ => true,
            },
            false => ends(cx, block, false) && ends(cx, block, true),
        }
}

/// Whether `block` is a display formula or holds one in the flow.
fn holds_display(cx: &Cx<'_>, block: &TextBlock) -> bool {
    is_display(cx, block)
        || (block.children.iter()).any(|child| match child {
            TextFlow::Block(child) => {
                child.table.is_none() && !leaves(cx, child) && holds_display(cx, child)
            }
            TextFlow::Paragraph(_) => false,
        })
}

/// Whether Word shows something `block` holds in the flow in a table, whose
/// cells the shapes' indents do not reach.
fn holds_table(cx: &Cx<'_>, block: &TextBlock) -> bool {
    block.table.is_some()
        || (block.children.iter()).any(|child| match child {
            TextFlow::Block(child) => {
                !leaves(cx, child)
                    && (super::templates::in_table(cx, child) || holds_table(cx, child))
            }
            TextFlow::Paragraph(_) => false,
        })
}

/// Whether `block`, or something it holds in the flow, sets its text in
/// columns in Word, whose paragraphs Word sets in from the columns' sides.
fn holds_columns(cx: &Cx<'_>, block: &TextBlock) -> bool {
    super::sections::opens(cx, block).is_some()
        || (block.children.iter()).any(|child| match child {
            TextFlow::Block(child) => !leaves(cx, child) && holds_columns(cx, child),
            TextFlow::Paragraph(_) => false,
        })
}

/// Whether something `block` holds in the flow has shapes of its own behind
/// it, which would be placed from its paragraphs' spaces, not its own box.
fn holds_backdrop(cx: &Cx<'_>, block: &TextBlock) -> bool {
    (block.children.iter()).any(|child| match child {
        TextFlow::Block(child) => {
            !leaves(cx, child)
                && (super::backdrop::placement(cx, child) != super::backdrop::Placement::None
                    || holds_backdrop(cx, child))
        }
        TextFlow::Paragraph(_) => false,
    })
}

/// Whether the Word template has a style of the name of one `block`'s
/// paragraphs take, which would stand for the one that sets them in: that of
/// `block`, or of what it holds, or else of the nearest around it.
fn templated(cx: &Cx<'_>, block: &TextBlock) -> bool {
    let theirs = |block: &TextBlock| {
        let source = super::styles::block_style(cx.props, block, &cx.headings)?;
        Some(cx.template_styles.contains(&source.name().to_lowercase()))
    };
    fn inside(block: &TextBlock, theirs: &dyn Fn(&TextBlock) -> Option<bool>) -> bool {
        (block.children.iter()).any(|child| match child {
            TextFlow::Block(child) => theirs(child) == Some(true) || inside(child, theirs),
            TextFlow::Paragraph(_) => false,
        })
    }
    !cx.template_styles.is_empty()
        && (inside(block, &theirs)
            || theirs(block)
                .or_else(|| cx.enclosing.iter().rev().find_map(|b| theirs(b)))
                .unwrap_or(false))
}

fn is_display(cx: &Cx<'_>, block: &TextBlock) -> bool {
    let formula = |m: &folio_core::text::TextMath| m.display && m.location == block.location;
    block.part.is_none() && cx.collected.maths.iter().any(formula)
}

/// Whether a block is no part of the text around it: a float, a footnote or
/// a margin note.
fn leaves(cx: &Cx<'_>, block: &TextBlock) -> bool {
    block.float
        || super::notes::is_margin_note(block)
        || block.element.namespace.is_none() && block.element.name.as_str() == "footnote"
        || super::drawing::out_of_flow(cx, block).is_some()
}

/// The first, or the `last`, of what `block` holds in the flow.
fn edge<'b>(cx: &Cx<'_>, block: &'b TextBlock, last: bool) -> Option<&'b TextFlow> {
    let flows = |child: &&TextFlow| match child {
        TextFlow::Block(child) => !leaves(cx, child),
        TextFlow::Paragraph(_) => true,
    };
    match last {
        true => block.children.iter().rfind(flows),
        false => block.children.iter().find(flows),
    }
}

/// Whether `block` starts, or at its `last` ends, with a paragraph of text
/// or a display formula, not a table, a picture, a ruled line or a space.
fn ends(cx: &Cx<'_>, block: &TextBlock, last: bool) -> bool {
    if is_display(cx, block) {
        return true;
    }
    let boxed = block_box(cx.props, block);
    let ruled = boxed.rules.is_some() || boxed.min_height > Abs::zero() || boxed.overlay;
    let kept = cx
        .spaces
        .contains_key(&(block.location, block.part.clone()));
    let pictured = block.part.is_none()
        && (cx.shaped.contains(&block.location)
            || cx.exports.is_some_and(|e| e.get(&block.location).is_some())
            || !super::templates::framed_as_block(cx, block));
    if block.table.is_some() || ruled || kept || pictured {
        return false;
    }
    match edge(cx, block, last) {
        Some(TextFlow::Paragraph(_)) => true,
        Some(TextFlow::Block(child)) => ends(cx, child, last),
        None => false,
    }
}

/// The room, in points, that the held line's distance from the text keeps for
/// half the leading of its first line, which is added to it (D-1763-1).
const LEADING: u32 = 6;

/// Whether a line of Word's cannot hold the text of `block` off the top of
/// the shapes ([`ParagraphBorders::hold_top`]): it starts with a formula,
/// whose frame Word would draw out of them; that line would be farther off
/// than Word sets one; the text stands in padding of its own, or what lies
/// behind the line is no colour of the block's, which would show it.
///
/// [`ParagraphBorders::hold_top`]: folio_ooxml::docx::ParagraphBorders::hold_top
fn propped(cx: &Cx<'_>, block: &TextBlock) -> bool {
    let boxed = block_box(cx.props, block);
    let (mut inner, mut space) = (Abs::zero(), 0);
    if is_item(cx, block) {
        return true;
    }
    let mut first = edge(cx, block, false);
    while let Some(TextFlow::Block(child)) = first {
        if is_display(cx, child) {
            return true;
        }
        inner += block_box(cx.props, child).inset().top;
        let format = super::styles::paragraph_format(cx.props, &child.style);
        space = space.max(format.space_before.unwrap_or(0));
        first = edge(cx, child, false);
    }
    let painted = |b: &TextBlock| {
        block_box(cx.props, b).background.is_some()
            || b.backdrop.as_ref().is_some_and(|b| !b.items.is_empty())
    };
    let behind =
        boxed.background.is_none() && (painted(block) || cx.enclosing.iter().any(|b| painted(b)));
    let top = twips(boxed.inset().top);
    inner > Abs::zero()
        || behind
        || top > 0 && top + space > (super::templates::MOST_SPACE - LEADING) * 20
}

/// How much more room Word leaves above the formula `block` starts with than
/// Folio, less the space above the formula inside the block, which gives way
/// first: none where it starts with text or a formula written as a picture,
/// or on a baseline grid, whose lines are exact.
fn above_formula(cx: &Cx<'_>, block: &TextBlock) -> u32 {
    let mut space = 0;
    let mut first = edge(cx, block, false);
    while let Some(TextFlow::Block(child)) = first {
        let format = super::styles::paragraph_format(cx.props, &child.style);
        space = space.max(format.space_before.unwrap_or(0));
        if is_display(cx, child) {
            let written = (cx.collected.maths.iter())
                .filter(|m| m.display && m.location == child.location)
                .all(|m| folio_ooxml::omml::fits(&m.formula));
            // The row of an item says what it leaves itself.
            return match super::grid::gridded(cx) || !written || is_item(cx, child) {
                true => 0,
                false => super::styles::above_formula(cx.props, &child.style).saturating_sub(space),
            };
        }
        first = edge(cx, child, false);
    }
    0
}

/// Whether `block` is a display formula that is a list's item, which Word
/// shows in a row of a table ([`super::tables::formula_item`]).
fn is_item(cx: &Cx<'_>, block: &TextBlock) -> bool {
    let item = |m: &folio_core::text::TextMath| {
        let marked = |lead: usize| {
            let text = &cx.collected.paragraphs[lead].paragraph.text;
            cx.marker_width(lead, text.len()).is_some()
        };
        m.display && m.location == block.location && m.lead.is_some_and(marked)
    };
    block.part.is_none() && cx.collected.maths.iter().any(item)
}

/// The border and padding at the top of `block`, or at its `last` at the
/// foot, and of what starts or ends it there, where that is such an item.
fn row_at(cx: &Cx<'_>, block: &TextBlock, last: bool) -> Option<Abs> {
    let inset = block_box(cx.props, block).inset();
    let own = if last { inset.bottom } else { inset.top };
    if is_item(cx, block) {
        return Some(own);
    }
    match edge(cx, block, last) {
        Some(TextFlow::Block(child)) => Some(own + row_at(cx, child, last)?),
        _ => None,
    }
}

/// Writes the border and padding at the top of `block`, whose frame shapes
/// draw, as an empty paragraph as tall, or as low as Word sets one where
/// there is none, which the shapes are anchored at, where no line can hold
/// them ([`propped`]): Word sets a formula on a line of its own only
/// where its paragraph holds nothing else, and drops the space before a
/// paragraph at the top of a page. Above a formula it is lower by what Word
/// itself leaves there, as far as the formula's own space does not make up
/// for that (D-1780-1).
pub(super) fn strut(cx: &mut Cx<'_>, block: &TextBlock) {
    if lines_alone(cx, block) || !propped(cx, block) {
        return;
    }
    // The padding inside it too above a row, which has none of its own.
    let height = twips(match row_at(cx, block, false) {
        Some(inset) => inset,
        None => block_box(cx.props, block).inset().top,
    });
    let flat = height == 0;
    let flow = (cx.body_flow(None)).map(|flow| flow.starting_frame(flat));
    let height = height
        .saturating_sub(above_formula(cx, block))
        .clamp(20, super::body::MAX_LINE);
    let sides = cx.place.sides(false);
    let style = cx.styles.exact_paragraph(&cx.defaults, flow, sides);
    // One that stands for no height takes no line of the grid.
    if !flat {
        super::grid::note(
            cx,
            super::grid::Snap::new(super::grid::SnapKind::Part, height),
        );
    }
    cx.drafts.push(Draft {
        style,
        format: ParagraphFormat {
            line_exact: Some(height),
            keep_next: Some(true),
            ..ParagraphFormat::default()
        },
        items: Vec::new(),
    });
}

/// Whether the ruled lines of `block` are all it shows in the flow, whose
/// first then holds the border and padding above it.
pub(super) fn lines_alone(cx: &Cx<'_>, block: &TextBlock) -> bool {
    let kept = cx
        .spaces
        .contains_key(&(block.location, block.part.clone()));
    kept || edge(cx, block, false).is_none() && !is_display(cx, block)
}

/// The sides of the frame of `block` that shapes draw, which hold what it
/// shows off them.
pub(super) fn sides(cx: &Cx<'_>, block: &TextBlock) -> ParagraphBorders {
    let boxed = super::body::frame_box(cx.props, block);
    let fill = boxed.background.as_ref().map(|paint| {
        let folio_component::Paint::Solid(color) = paint;
        Rgb(color.r, color.g, color.b)
    });
    let (border, padding) = (&boxed.border, &boxed.padding);
    ParagraphBorders {
        top: side(&border.top, padding.top, fill),
        left: side(&border.left, padding.left, fill),
        bottom: side(&border.bottom, padding.bottom, fill),
        right: side(&border.right, padding.right, fill),
        behind: true,
        held_top: false,
        below_top: 0,
        drawn_in: false,
    }
}

/// Notes the paragraphs of text in a frame with a line that a formula or a
/// picture makes higher than its text, before the styles are made: they keep
/// lines at least as high as Folio's ([`super::styles::Styles::high`]).
/// `paragraphs` holds the paragraph of the text stage each draft was made
/// from, whose lines layout sets.
pub(super) fn high_lines(
    cx: &mut Cx<'_>,
    drafts: &[Draft],
    paragraphs: &std::collections::HashMap<usize, usize>,
) {
    for (at, draft) in drafts.iter().enumerate() {
        let Some(height) = cx.styles.framed_line(&draft.style) else {
            continue;
        };
        if !super::tables::high_line(draft) {
            continue;
        }
        let Some(&index) = paragraphs.get(&at) else {
            continue;
        };
        let laid = super::grid::lines_of(cx, at).and_then(|l| l.paragraphs.get(index).cloned());
        let (Some(laid), Some(text)) = (laid, cx.collected.paragraphs.get(index)) else {
            continue;
        };
        // Where a fraction or the like stands in it.
        let tall: Vec<usize> = (text.objects.iter())
            .filter(|object| {
                let formula = object.math.map(|m| &cx.collected.maths[m.formula].formula);
                formula.is_some_and(folio_ooxml::omml::tall)
            })
            .map(|object| object.at)
            .collect();
        // Past what rounding makes of a line of text, for a picture.
        let high = |line: &folio_core::layout::Line| {
            twips(line.ascent + line.descent) > height + 1
                || tall.iter().any(|at| line.range.contains(at))
        };
        if let (Some(first), Some(last)) = (laid.lines.first(), laid.lines.last())
            && laid.lines.iter().any(high)
        {
            cx.styles.high(&draft.style, (high(first), high(last)));
        }
    }
}

/// Writes the border and padding at the foot of `block`, whose frame shapes
/// draw, as an empty paragraph as tall where it ends with the row of an item
/// that is a formula ([`super::tables::formula_item`]): a row has no space
/// after it that the shapes would reach down over. Where there is neither,
/// nothing is written, so that the spaces inside and below it are one.
pub(super) fn foot(cx: &mut Cx<'_>, block: &TextBlock) {
    let Some(inset) = row_at(cx, block, true).filter(|inset| *inset > Abs::zero()) else {
        return;
    };
    // Its ruled lines stand below that row.
    if block_box(cx.props, block).rules.is_some() || !super::tables::ends_with_item(cx) {
        return;
    }
    let keep_next = cx.kept_with_next().then_some(true);
    let height = twips(inset);
    let height = height.clamp(20, super::body::MAX_LINE);
    let flow = cx.body_flow(None);
    let sides = cx.place.sides(false);
    let style = cx.styles.exact_paragraph(&cx.defaults, flow, sides);
    super::grid::note(
        cx,
        super::grid::Snap::new(
            super::grid::SnapKind::Block(folio_core::layout::GridAlign::Below),
            height,
        ),
    );
    cx.drafts.push(Draft {
        style,
        format: ParagraphFormat {
            line_exact: Some(height),
            keep_next,
            ..ParagraphFormat::default()
        },
        items: Vec::new(),
    });
}

/// How far a side that shapes draw holds the text off: its `padding` and
/// its border, or a hairline of the padding's own; in the colour of the
/// `fill` behind it, or white.
fn side(stroke: &Option<Stroke>, padding: Abs, fill: Option<Rgb>) -> Option<FrameSide> {
    let color = fill.unwrap_or(Rgb(0xff, 0xff, 0xff));
    match stroke {
        Some(stroke) => Some(FrameSide {
            border: Border {
                color,
                ..stroke_border(stroke)
            },
            space: padding.to_pt().round().max(0.0) as u32,
        }),
        None => super::templates::padding_side(Some(color), padding, MOST_SPACE),
    }
}
