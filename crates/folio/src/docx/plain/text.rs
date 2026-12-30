//! The paragraphs of an easy-to-edit document: the style each takes, named
//! after what it is, and its number.

use folio_component::{Location, QualifiedName, Value};
use folio_core::layout::{BlockBox, hanging};
use folio_core::resolve::Target;
use folio_core::style::{ComputedStyle, Properties, TRAILER_PART};
use folio_core::text::{CollectedParagraph, TextBlock, TextFlow, TextMath};
use folio_ooxml::docx::numbering::NumRef;
use folio_ooxml::docx::{Align, BuiltinStyle, Inline, LineHeight, ParagraphFormat, Run, RunFormat};
use folio_ooxml::omml::PositionTab;

use super::super::body::{Draft, Item, math_run, omml};
use super::super::numbering::{self, LIST_INDENT, Start};
use super::super::runs::RunContext;
use super::super::styles::plain::Use;
use super::super::styles::{self, Mask, StyleSource, block_style, complete_run, twips};
use super::super::{Cx, fields, notes};
use super::{EQUATION, line, state};

/// A number a template sets in a column beside its element's text.
#[derive(Debug)]
pub(super) struct Number<'a> {
    /// The element.
    pub(super) of: &'a TextBlock,
    pub(super) shown: Shown,
    /// How far the text is from the start of the number.
    pub(super) gutter: i32,
}

/// How a number is shown.
#[derive(Debug, Clone)]
pub(super) enum Shown {
    /// As an item of a Word list.
    Item(NumRef),
    /// As text, where Word cannot count it.
    Text(String),
}

/// An element's name as a style's: `mark-scheme_note` as `Mark Scheme
/// Note`.
pub(super) fn title(name: &QualifiedName) -> String {
    title_case(name.name.as_str())
}

fn title_case(name: &str) -> String {
    name.split(['-', '_'])
        .filter(|word| !word.is_empty())
        .map(|word| {
            let mut chars = word.chars();
            let first = chars.next().map(|c| c.to_uppercase().to_string());
            first.unwrap_or_default() + chars.as_str()
        })
        .collect::<Vec<_>>()
        .join(" ")
}

/// Whether a block is the element `name` of the core.
fn is(block: &TextBlock, name: &str) -> bool {
    block.part.is_none() && block.element.namespace.is_none() && block.element.name.as_str() == name
}

pub(super) fn is_part(block: &TextBlock, name: &str) -> bool {
    block.part.as_ref().is_some_and(|p| p.as_str() == name)
}

/// The first or last paragraph a block holds: none where the rule of a
/// trailer comes before it, which has the spaces there ([`at_edge`]).
fn edge(props: &Properties, block: &TextBlock, last: bool) -> Option<usize> {
    match end(props, block, last, is_part(block, TRAILER_PART))? {
        Edge::Paragraph(index) => Some(index),
        Edge::Rule(_) => None,
    }
}

/// Whether `rule`, the rule of a trailer in `block`, is what the block
/// starts or ends with.
pub(in crate::docx) fn at_edge(
    props: &Properties,
    block: &TextBlock,
    last: bool,
    rule: &TextBlock,
) -> bool {
    matches!(
        end(props, block, last, is_part(block, TRAILER_PART)),
        Some(Edge::Rule(at)) if std::ptr::eq(at, rule)
    )
}

/// What a block starts or ends with.
enum Edge<'a> {
    Paragraph(usize),
    /// The rule of a trailer, where it draws a line.
    Rule(&'a TextBlock),
}

fn end<'a>(
    props: &Properties,
    block: &'a TextBlock,
    last: bool,
    trailer: bool,
) -> Option<Edge<'a>> {
    let drawn = |block: &TextBlock| {
        let border = BlockBox::for_office(&block.style, props, block.span).border;
        border.top.is_some() || border.bottom.is_some()
    };
    let of = |flow: &'a TextFlow| match flow {
        &TextFlow::Paragraph(index) => Some(Edge::Paragraph(index)),
        TextFlow::Block(block) if trailer && is_part(block, "rule") => {
            drawn(block).then_some(Edge::Rule(block))
        }
        TextFlow::Block(block) => end(props, block, last, trailer || is_part(block, TRAILER_PART)),
    };
    match last {
        true => block.children.iter().rev().find_map(of),
        false => block.children.iter().find_map(of),
    }
}

/// What a paragraph's style is named after.
struct Named<'a> {
    source: StyleSource,
    /// The block whose spaces are the paragraph's too.
    block: Option<&'a TextBlock>,
    /// Whether it is an item of a list of the core, or more of one.
    list: Option<bool>,
}

/// What a paragraph is, as far as its style's name goes.
struct Facts<'r> {
    run: &'r RunFormat,
    align: Option<Align>,
    /// The element whose number it has.
    number: Option<Location>,
    /// Whether it holds pictures alone.
    picture: bool,
    mask: Mask,
}

/// The name and block of the style of a paragraph written now.
fn named<'a>(cx: &mut Cx<'a>, facts: &Facts<'_>) -> Named<'a> {
    let base = state(cx).base.min(cx.enclosing.len());
    let cell = state(cx).cell;
    let framed = state(cx).frame.as_ref().map(|f| f.of);
    let blocks: Vec<&'a TextBlock> = cx.enclosing[base..].to_vec();
    let of = |source: &str, block| Named {
        source: StyleSource::Named(source.to_owned()),
        block,
        list: None,
    };
    if facts.picture && cell.is_none() && !cx.note_style {
        let figure = blocks.iter().rev().find(|b| is(b, "figure")).copied();
        return of("Figure", figure);
    }
    for (at, block) in blocks.iter().copied().enumerate().rev() {
        if notes::is_footnote(block) {
            return Named {
                source: StyleSource::Builtin(BuiltinStyle::FootnoteText),
                block: None,
                list: None,
            };
        }
        if is_part(block, folio_core::style::HEADER_PART) {
            return of(&format!("{} Title", owner_name(cx, block)), Some(block));
        }
        if block.part.is_some() {
            if let Some(source) = block_style(cx.props, block, &cx.headings) {
                return Named {
                    source,
                    block: Some(block),
                    list: None,
                };
            }
            if is_part(block, "caption") {
                return of("caption", Some(block));
            }
            continue;
        }
        let item = facts.number == Some(block.location);
        let counted = item || state(cx).numbered.contains(&block.location);
        if is(block, "list-item") || is(block, "enum-item") {
            // Its own export name, or its list's.
            let list = at.checked_sub(1).map(|above| blocks[above]);
            let list = list.filter(|b| is(b, "list") || is(b, "enum"));
            let own = [Some(block), list].into_iter().flatten();
            let own = (own.filter(|b| b.part.is_none()))
                .find_map(|b| styles::export_name(cx.props, &b.style));
            let builtin = own.as_deref().and_then(styles::builtin_named);
            // `Normal` is the text around the list: no style of its own.
            let own = own.filter(|_| builtin != Some(BuiltinStyle::Normal));
            if let Some(builtin) = builtin.filter(|_| own.is_some()) {
                return Named {
                    source: StyleSource::Builtin(builtin),
                    block: Some(block),
                    list: Some(item),
                };
            }
            let name = match (own, item, is(block, "list-item")) {
                (Some(name), true, _) => name.to_string(),
                (Some(name), false, _) => format!("{name} Continue"),
                (None, false, _) => "List Continue".to_owned(),
                (None, true, true) => "List Bullet".to_owned(),
                (None, true, false) => "List Number".to_owned(),
            };
            let named = of(&name, Some(block));
            return Named {
                list: Some(item),
                ..named
            };
        }
        if let Some(name) = [("quote", "Quote"), ("code", "Code")]
            .into_iter()
            .find_map(|(element, name)| is(block, element).then_some(name))
            && styles::export_name(cx.props, &block.style).is_none()
        {
            return of(name, Some(block));
        }
        let source = match block_style(cx.props, block, &cx.headings) {
            Some(StyleSource::Builtin(BuiltinStyle::Normal)) => continue,
            Some(StyleSource::Named(name)) => Some(name),
            Some(source) => {
                return Named {
                    source,
                    block: Some(block),
                    list: None,
                };
            }
            None if block.element.namespace.is_some()
                && (counted || framed == Some(block.location)) =>
            {
                Some(title(&block.element))
            }
            None if framed == Some(block.location) => Some(title(&block.element)),
            None => None,
        };
        if let Some(mut name) = source {
            // One in another of its element, such as a part of a part.
            for _ in blocks[..at].iter().filter(|b| {
                b.part.is_none() && b.element == block.element && b.location != block.location
            }) {
                name = format!("Sub{}", name.to_lowercase());
            }
            if counted && !item {
                name = match facts.align {
                    Some(Align::End) => format!("{name} Total"),
                    _ => format!("{name} Text"),
                };
            }
            return of(&name, Some(block));
        }
        if notes::is_margin_note(block) {
            return of("Margin Note", None);
        }
    }
    match cell {
        Some(true) => return of("Table Heading", None),
        Some(false) => return of("Table Text", None),
        None => {}
    }
    // Text that looks unlike the document's is named after its element.
    let plain = styles::run_format(cx.props, &cx.collected.root.style, &cx.refs);
    let plain = complete_run(&plain, &cx.defaults);
    let look = complete_run(facts.run, &cx.defaults);
    let turned = matches!(facts.align, Some(Align::Center | Align::End));
    if facts.mask == 0 && (look != plain || turned) {
        let of_note = |b: &&&TextBlock| {
            b.part.is_none()
                && ![
                    "doc",
                    "paragraph",
                    "section",
                    "styled",
                    "slide",
                    "list",
                    "enum",
                ]
                .iter()
                .any(|name| is(b, name))
        };
        // In a box or a cell of its own, the block that is.
        let around = base.checked_sub(1).and_then(|b| cx.enclosing.get(b));
        if let Some(block) = blocks.iter().rev().find(of_note).copied() {
            return of(&title(&block.element), None);
        }
        if let Some(block) = around.filter(|b| of_note(b)) {
            return of(&format!("{} Text", title(&block.element)), None);
        }
    }
    Named {
        source: StyleSource::Builtin(BuiltinStyle::Normal),
        block: None,
        list: None,
    }
}

/// The style name of the element a template's piece is of.
fn owner_name(cx: &Cx<'_>, part: &TextBlock) -> String {
    let owner =
        (cx.enclosing.iter().rev()).find(|b| b.part.is_none() && b.location == part.location);
    owner
        .and_then(|b| styles::export_name(cx.props, &b.style))
        .unwrap_or_else(|| title(&part.element))
}

/// The style of a paragraph that is made elsewhere in the look of `style`,
/// holding `items`.
pub(in crate::docx) fn style(cx: &mut Cx<'_>, style: &ComputedStyle, items: &[Item]) -> String {
    let picture = items.is_empty();
    let (start, end) = cx.place.text();
    let format = ParagraphFormat {
        indent_start: Some(start),
        indent_end: Some(end),
        ..ParagraphFormat::default()
    };
    let (id, _) = used(cx, style, format, None, picture, None);
    id
}

/// Notes the style of a paragraph in the computed style `style` whose own
/// formatting is `format`: `index` names it in the text stage and `number`
/// is the element whose number it has. Returns its id and source.
fn used(
    cx: &mut Cx<'_>,
    style: &ComputedStyle,
    mut format: ParagraphFormat,
    index: Option<usize>,
    picture: bool,
    number: Option<Location>,
) -> (String, StyleSource) {
    let props = cx.props;
    let run = styles::run_format(props, style, &cx.refs);
    let own = styles::paragraph_format(props, style);
    let mask = (cx.enclosing.iter())
        .filter_map(|b| cx.masks.get(&b.location))
        .fold(0, |mask, fields| mask | fields);
    let facts = Facts {
        run: &run,
        align: own.align,
        number,
        picture,
        mask,
    };
    let named = named(cx, &facts);
    let space = |a: Option<u32>, b: Option<u32>| a.max(b);
    format.space_before = own.space_before;
    format.space_after = own.space_after;
    // Text beside a rule in a trailer is in the trailer's own style, whose
    // spaces are the rule's there.
    if let Some(trailer) = cx.enclosing.last().filter(|b| is_part(b, TRAILER_PART))
        && index.is_some()
    {
        if edge(props, trailer, false) != index {
            format.space_before = Some(0);
        }
        if edge(props, trailer, true) != index {
            format.space_after = Some(0);
        }
    }
    let around = named
        .block
        .map(|b| (b, styles::paragraph_format(props, &b.style)));
    if let Some((block, around)) = &around {
        let first = index.is_none() || number.is_some() || edge(props, block, false) == index;
        let last = index.is_none() || edge(props, block, true) == index;
        if first {
            format.space_before = space(format.space_before, around.space_before);
        }
        if last {
            format.space_after = space(format.space_after, around.space_after);
        }
    }
    // A figure ends with its caption, or starts with it.
    if named.source == StyleSource::Named("caption".into())
        && let Some(figure) = cx.enclosing.iter().rev().find(|b| is(b, "figure"))
    {
        let around = styles::paragraph_format(props, &figure.style);
        if edge(props, figure, false) == index {
            format.space_before = space(format.space_before, around.space_before);
        }
        if edge(props, figure, true) == index {
            format.space_after = space(format.space_after, around.space_after);
        }
    }
    // A cell's own margins stand around its text.
    if state(cx).cell.is_some() {
        let base = state(cx).base;
        let last = (cx.enclosing.get(base)).is_none_or(|cell| edge(props, cell, true) == index);
        format.space_after = match last {
            true => None,
            false => space(format.space_before, format.space_after),
        };
        format.space_before = None;
    }
    // The items of a list stand together, and the list apart.
    if named.list.is_some() && space(format.space_before, format.space_after).is_none() {
        let list = (cx.enclosing.iter())
            .find(|b| is(b, "list") || is(b, "enum"))
            .map(|b| styles::paragraph_format(props, &b.style));
        if let Some(list) = list {
            format.space_before = list.space_before;
            format.space_after = list.space_after;
            format.contextual = Some(true);
        }
    }
    format.align = own.align;
    format.hyphenate = own.hyphenate;
    format.keep_lines = own.keep_lines;
    let component = |b: &TextBlock| b.element.namespace.is_some() && b.part.is_none();
    let named_text = around.as_ref().is_some_and(|(b, _)| {
        component(b)
            && cx
                .plain
                .as_ref()
                .is_some_and(|p| p.numbered.contains(&b.location))
    });
    let total = facts.align == Some(Align::End) && number.is_none();
    let caption = |cx: &Cx<'_>, after: bool| {
        // Whether the figure around it has something after, or before, it.
        let figure = cx.enclosing.iter().rev().find(|b| is(b, "figure"))?;
        let captioned = (figure.children.iter())
            .position(|c| matches!(c, TextFlow::Block(b) if is_part(b, "caption")))?;
        Some(match after {
            true => captioned + 1 < figure.children.len(),
            false => captioned > 0,
        })
    };
    // Whether it is of the title of a long box, which has a row of its own.
    let framing = cx.plain.as_ref().and_then(|p| p.framing);
    let title = framing.is_some_and(|framing| {
        framing.titled
            && (cx.enclosing.iter())
                .any(|b| b.location == framing.at && is_part(b, folio_core::style::HEADER_PART))
    });
    let in_cell = state(cx).cell.is_some();
    let loose = styles::loose_term(&cx.enclosing, in_cell);
    let keep = own.keep_next == Some(true) && !loose
        || title
        || number.is_some() && around.as_ref().is_some_and(|(b, _)| component(b))
        || named_text && !total
        || picture && caption(cx, false) == Some(true)
        || named.source == StyleSource::Named("caption".into()) && caption(cx, true) == Some(true)
        // A box's title stands with its text.
        || (cx.enclosing.last()).is_some_and(|b| is_part(b, folio_core::style::HEADER_PART));
    // Word would keep the whole row with what follows its table, but a
    // title's own row with the row below it.
    let keep = keep && (framing.is_none() || title);
    format.keep_next = keep.then_some(true);
    if format.line.is_none() && format.line_exact.is_none() {
        format.line = Some(match picture {
            // A picture is as high as its line.
            true => LineHeight::Multiple(240),
            false => line(cx, style),
        });
    }
    if let StyleSource::Builtin(BuiltinStyle::Heading(level)) = named.source {
        format.outline_level = Some(level.clamp(1, 9) - 1);
        if let Some((block, _)) = &around {
            fields::note_outline(cx, block.location, format.outline_level);
        }
    }
    if let Some(frame) = state(cx).frame.clone() {
        format.borders = frame.borders;
        format.shading = frame.shading;
    }
    format.page_break_before = std::mem::take(&mut state(cx).page_break).then_some(true);
    follow(cx, &named.source, number);
    let source = named.source.clone();
    let id = state(cx).uses.note(Use {
        source: named.source,
        run,
        format,
        mask,
    });
    (id, source)
}

/// Says which style Enter gives after a paragraph, where that is not one
/// more of its own ([`super::super::styles::plain`]).
fn follow(cx: &mut Cx<'_>, source: &StyleSource, number: Option<Location>) {
    let normal = StyleSource::Builtin(BuiltinStyle::Normal);
    let StyleSource::Named(name) = source else {
        return;
    };
    let named = |name: &str| StyleSource::Named(name.to_owned());
    match name.as_str() {
        "Figure" => state(cx).uses.follow(source, named("caption")),
        "caption" => state(cx).uses.follow(source, normal),
        _ => {}
    }
    for end in [" Total", " Title"] {
        if let Some(owner) = name.strip_suffix(end) {
            state(cx).uses.follow(source, named(owner));
        }
    }
    // The first numbered element in another kind is what comes after it: a
    // question's part, but not a part's part, as another part is likelier.
    if let Some(number) = number {
        let outer = (cx.enclosing.iter().rev())
            .filter(|b| b.part.is_none() && b.location != number)
            .find(|b| {
                b.element.namespace.is_some()
                    && cx
                        .plain
                        .as_ref()
                        .is_some_and(|p| p.numbered.contains(&b.location))
            })
            .copied();
        let inner = (cx.enclosing.iter()).find(|b| b.part.is_none() && b.location == number);
        if let Some(outer) = outer
            && inner.is_some_and(|inner| inner.element != outer.element)
        {
            let depth = (cx.enclosing.iter())
                .take_while(|b| b.location != outer.location)
                .filter(|b| b.part.is_none() && b.element == outer.element)
                .count();
            let name = styles::export_name(cx.props, &outer.style)
                .unwrap_or_else(|| title(&outer.element));
            let name = (0..depth).fold(name, |n, _| format!("Sub{}", n.to_lowercase()));
            state(cx).uses.follow(&named(&name), source.clone());
        }
    }
}

/// Writes a number that no paragraph took, in a paragraph of its own.
pub(super) fn flush_number(cx: &mut Cx<'_>) {
    let Some(number) = state(cx).number.take() else {
        return;
    };
    let mut format = ParagraphFormat::default();
    let mut items = Vec::new();
    let mut direct = ParagraphFormat::default();
    let provenance = cx.id(number.of.span, number.of.location);
    match number.shown {
        Shown::Item(reference) => direct.numbering = Some(reference),
        Shown::Text(text) => {
            format.indent_start = Some(cx.place.text().0);
            format.hanging = Some(number.gutter);
            items.push(Item::Inline(Inline::Run(Run::new(&text, provenance))));
        }
    }
    let of = number.of.location;
    // It is of its element, wherever the walk is.
    let kept = state(cx).base;
    let depth = cx
        .enclosing
        .iter()
        .rposition(|b| b.location == of && b.part.is_none());
    let inside = depth.map(|depth| cx.enclosing.split_off(depth + 1));
    let (style, _) = used(cx, &number.of.style, format, None, false, Some(of));
    cx.enclosing.extend(inside.into_iter().flatten());
    state(cx).base = kept;
    state(cx).numbered.insert(of);
    if direct.numbering.is_some() {
        let at = cx.drafts.len();
        state(cx).items.insert(of, at);
    }
    cx.drafts.push(Draft {
        style,
        format: direct,
        items,
    });
}

/// How far a paragraph's number hangs from its text.
fn gutter(cx: &Cx<'_>, paragraph: &CollectedParagraph) -> i32 {
    match (paragraph.hang, numbering::waits(cx)) {
        (Some(hang), _) => twips(hang.gutter) as i32,
        // Of a list set without a gutter, as Word's own lists have.
        (None, Some(_)) => LIST_INDENT,
        (None, None) => 0,
    }
}

/// Plans the start of a paragraph: its number, whose list takes the place
/// of its text.
pub(super) fn start(
    cx: &mut Cx<'_>,
    paragraph: &CollectedParagraph,
    format: &mut ParagraphFormat,
) -> Start {
    let gutter = gutter(cx, paragraph);
    let heading = numbering::waits(cx).is_some_and(|b| is(b, "heading"));
    let hangs = numbering::waits(cx).is_none_or(|b| hanging(&b.style, cx.props).is_some());
    let left = cx.place.text().0;
    // Without a gutter in layout, the text is a level further in.
    let text = match hangs {
        true => left.max(gutter),
        false => left.max(0) + if left >= gutter { 0 } else { gutter },
    };
    state(cx).indent = (!heading || hangs).then_some((text, gutter));
    let start = numbering::start(cx, paragraph, format, false);
    state(cx).indent = None;
    format.hanging = None;
    format.indent_start = None;
    start
}

/// Writes a paragraph of the text stage.
pub(in crate::docx) fn text(cx: &mut Cx<'_>, index: usize) {
    let collected = cx.collected;
    let paragraph = &collected.paragraphs[index];
    // A number of its own comes after the one that waits.
    if numbering::waits(cx).is_some() {
        flush_number(cx);
    }
    let waiting = numbering::waits(cx).map(|b| b.location);
    let mut own = ParagraphFormat::default();
    let start = start(cx, paragraph, &mut own);
    write(cx, index, Vec::new(), start, own, waiting);
}

/// Writes a paragraph whose start is planned, after `before`.
fn write(
    cx: &mut Cx<'_>,
    index: usize,
    before: Vec<Item>,
    mut start: Start,
    mut own: ParagraphFormat,
    waiting: Option<Location>,
) {
    let collected = cx.collected;
    let paragraph = &collected.paragraphs[index];
    let mask = (cx.enclosing.iter())
        .filter_map(|b| cx.masks.get(&b.location))
        .fold(0, |mask, fields| mask | fields);
    let context = RunContext {
        paragraph,
        mask,
        exported: true,
        start: &start,
        pieces: None,
    };
    let mut items = cx.runs(&context, &mut own);
    items.splice(0..0, before);
    if items.is_empty() && !start.numbered {
        for paragraph in super::super::run_in::notes(cx, paragraph) {
            notes::after_paragraph(cx, paragraph);
        }
        return;
    }
    let picture = !start.numbered
        && start.field.is_none()
        && items.iter().all(|item| {
            matches!(
                item,
                Item::Laid { .. }
                    | Item::Native(_)
                    | Item::Missing(..)
                    | Item::Dynamic(..)
                    | Item::Slide { .. }
                    | Item::Inline(
                        Inline::Picture(_) | Inline::FormattedPicture(..) | Inline::Mark(_)
                    )
            )
        });
    let taken = state(cx).number.take();
    let listed = matches!(&taken, Some(taken) if matches!(taken.shown, Shown::Item(_)));
    let mut number = start.numbered.then_some(waiting).flatten();
    start.numbered |= listed;
    fields::paragraph(cx, paragraph, &start, &mut items);
    let framed = state(cx).frame.is_some();
    let (left, right) = match framed {
        true => cx.place.in_frame(),
        false => cx.place.text(),
    };
    let mut format = ParagraphFormat {
        end_tab: own.end_tab,
        ..ParagraphFormat::default()
    };
    let mut shift = None;
    if let Some(taken) = taken {
        number = Some(taken.of.location);
        match taken.shown {
            Shown::Item(reference) => own.numbering = Some(reference),
            Shown::Text(text) => {
                let provenance = cx.id(taken.of.span, taken.of.location);
                let run = Run::new(&format!("{text}\t"), provenance);
                items.insert(0, Item::Inline(Inline::Run(run)));
                shift = Some(taken.gutter);
            }
        }
    }
    // The level of a list places its items.
    if own.numbering.is_none() || !start.numbered && number.is_none() {
        format.indent_start = Some(left);
        format.hanging = shift.or(paragraph.hang.map(|h| twips(h.gutter) as i32));
        if format.hanging.is_none() {
            format.first_line = styles::first_line(cx.props, &paragraph.style);
        }
    }
    format.indent_end = Some(right);
    // Before its style is named, which tells the first from the rest.
    let (style, source) = used(cx, &paragraph.style, format, Some(index), picture, number);
    state(cx).numbered.extend(number);
    let at = cx.drafts.len();
    if let Some(of) = number.filter(|_| own.numbering.is_some()) {
        state(cx).items.insert(of, at);
    }
    if let StyleSource::Named(name) = &source
        && let Some(question) = name.strip_suffix(" Total")
    {
        total(cx, question, &mut items);
        // It stands with what is above it.
        super::keep_end(cx);
    }
    cx.drafts.push(Draft {
        style,
        format: ParagraphFormat {
            numbering: own.numbering,
            ..ParagraphFormat::default()
        },
        items,
    });
    for paragraph in super::super::run_in::notes(cx, paragraph) {
        notes::after_paragraph(cx, paragraph);
    }
}

/// Makes the number of its question in a total (`Total for Question 3`) a
/// field that shows the number of the last paragraph in the style `question`
/// above it, so that it follows when questions are added or moved.
fn total(cx: &mut Cx<'_>, question: &str, items: &mut Vec<Item>) {
    let block = cx.plain.as_ref().and_then(|state| {
        (cx.enclosing.iter().rev())
            .find(|b| b.part.is_none() && state.numbered.contains(&b.location))
            .copied()
    });
    let Some(block) = block else {
        return;
    };
    let location = block.location;
    let project = cx.build.project(cx.db);
    let lang = match block.style.value(cx.props, cx.props.builtin("lang")) {
        Some(Value::Str(lang)) => folio_text::Lang::new(lang),
        _ => None,
    };
    let declared = || folio_text::Lang::new(&project.manifest(cx.db).project.lang.v.to_string());
    let term = (lang.or_else(declared))
        .and_then(|lang| folio_core::model::term(cx.db, project, &block.element, &lang));
    let Some(term) = term else {
        return;
    };
    let number = folio_core::pipeline::resolution(cx.db, cx.build)
        .and_then(|r| r.number(Target::element(location)))
        .and_then(|n| n.number.clone());
    // Word leaves out the full stops after a number.
    let Some(number) = number.map(|n| n.trim_end_matches('.').to_owned()) else {
        return;
    };
    let Some(&item) = state(cx).items.get(&location) else {
        return;
    };
    let quotable = !number.is_empty() && !question.contains(['"', '\\']);
    let instruction = format!("STYLEREF \"{question}\" \\n");
    if quotable && fields::number(items, &term, &number, instruction.clone()) {
        let at = cx.drafts.len();
        state(cx).totals.push((at, item, instruction));
    }
}

/// Writes a display formula: a paragraph of its own, or, where it starts
/// an item, in the line of the item's paragraph.
pub(super) fn display<'a>(cx: &mut Cx<'a>, math: &'a TextMath, block: &'a TextBlock) {
    let provenance = cx.id(math.span, math.location);
    let fits = folio_ooxml::omml::fits(&math.formula);
    // Lines numbered one by one need a display of their own.
    let lines = cx.line_numbers(math);
    let numbered = lines.iter().any(Option::is_some);
    if let Some(lead) = (math.lead).filter(|_| fits && !numbered && numbering::waits(cx).is_some())
    {
        let at = cx.drafts.len();
        let collected = cx.collected;
        let waiting = numbering::waits(cx).map(|b| b.location);
        let mut own = ParagraphFormat::default();
        let start = start(cx, &collected.paragraphs[lead], &mut own);
        let bold = styles::run_format(cx.props, &block.style, &cx.refs).bold == Some(true);
        let run = math_run(omml(math, None, false, provenance), bold);
        let mut items = vec![Item::Inline(Inline::Math(run))];
        let target = Target::element(math.location);
        let shown = folio_core::pipeline::resolution(cx.db, cx.build)
            .and_then(|r| r.number(target))
            .and_then(|n| n.number.clone());
        if let Some(shown) = shown {
            items.push(Item::Inline(Inline::PositionTab(PositionTab::End)));
            items.extend(cx.equation_number(target, &shown, provenance));
        }
        write(cx, lead, items, start, own, waiting);
        // The notes of its text come after it.
        fields::display(cx, math.location, at..at + 1);
        return;
    }
    // A marker with no paragraph of its formula's stands above it.
    if let Some(lead) = (math.lead).filter(|_| !numbering::marked_already(cx)) {
        text(cx, lead);
    }
    flush_number(cx);
    let first = cx.drafts.len();
    let paragraphs = match fits {
        true => cx.display_paragraphs(math, block, &lines),
        false => {
            cx.warn_once(
                "math-too-large-display",
                math.span,
                "a formula too large for Word's equations is a picture",
            );
            vec![vec![Item::Laid {
                location: math.location,
                alt: math.formula.reading(&math.settings.number).to_string(),
                provenance,
                cropped: true,
            }]]
        }
    };
    let props = cx.props;
    let own = styles::paragraph_format(props, &block.style);
    let (start, end) = cx.place.text();
    let name = styles::export_name(props, &block.style).unwrap_or_else(|| EQUATION.into());
    let run = styles::run_format(props, &block.style, &cx.refs);
    for items in paragraphs {
        let page = std::mem::take(&mut state(cx).page_break);
        let frame = state(cx).frame.clone();
        let (start, end) = match frame {
            Some(_) => cx.place.in_frame(),
            None => (start, end),
        };
        let format = ParagraphFormat {
            space_before: own.space_before,
            space_after: own.space_after,
            keep_next: own.keep_next,
            page_break_before: page.then_some(true),
            line: Some(line(cx, &block.style)),
            align: (!fits).then_some(Align::Center),
            indent_start: Some(start),
            indent_end: Some(end),
            borders: frame.as_ref().and_then(|f| f.borders),
            shading: frame.and_then(|f| f.shading),
            ..ParagraphFormat::default()
        };
        let source = StyleSource::Named(name.clone());
        super::note_in(cx, (source, run.clone()), format, 0, items);
    }
    fields::display(cx, math.location, first..cx.drafts.len());
}
