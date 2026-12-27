//! Collecting the inline content of a paragraph.

use ecow::eco_format;
use folio_component::{Abs, BODY, ElementKind, Location, Value};
use folio_syntax::Span;
use folio_text::OBJECT;

use crate::diag::{self, Diagnostic};
use crate::eval::{self, Content, Element, Node};
use crate::locate::StyledChildren;
use crate::resolve::UNRESOLVED;
use crate::style::{ComputedStyle, StyledNode, builtin_id};

use super::builder::{Builder, Quote};
use super::image::is_image;
use super::math::MathChunk;
use super::role::{LayoutRole, is_builtin};
use super::types::{TextAnchor, TextBox, TextSource};
use super::{Anchored, Collector};

impl Collector<'_> {
    /// Adds inline content to a paragraph. Elements anchored in it whose
    /// content is blocks (notes, floats) go to `anchored`, a footnote with
    /// its index in [`Text::notes`](super::Text::notes).
    pub(super) fn inline<'a>(
        &mut self,
        content: &'a Content,
        style: &ComputedStyle,
        span: Span,
        kids: &mut StyledChildren<'a>,
        out: &mut Builder,
        anchored: &mut Vec<Anchored<'a>>,
    ) {
        for node in content.nodes() {
            let after_left_out = std::mem::take(&mut self.left_out_note);
            match node {
                // Text that records no node, such as a string joined to
                // content, stands for the whole element that holds it.
                Node::Text { text, span: own } if own.is_detached() => {
                    out.push_part(text, style, self.owner, TextSource::WHOLE, false);
                }
                Node::Text { text, span: own } => out.push(text, style, *own),
                // A space next to a forced line break would start or end a
                // line, so it is dropped; one next to a horizontal space
                // is that space (SPEC §4.2, D-1345-2). Spaces on both sides
                // of what draws nothing, such as a note's unmarked anchor,
                // are one (SPEC §7.2, D-1833-1).
                Node::Space(own) | Node::Parbreak(own) => {
                    let shown = out.shown();
                    let doubled = after_left_out && (shown.is_empty() || shown.ends_with(' '))
                        || out.ends_unseen() && out.ends_in_own_space();
                    if !shown.ends_with('\u{2028}') && !doubled && !out.ends_in_gap() {
                        out.push_implied(" ", style, own.or(span));
                    }
                }
                Node::Linebreak(own) => {
                    out.trim_space();
                    out.push_implied("\u{2028}", style, own.or(span));
                }
                Node::Quote { double, span: own } => {
                    let lang = self.settings(style, span).lang;
                    out.quote(Quote {
                        double: *double,
                        style: style.clone(),
                        lang,
                        span: own.or(span),
                    });
                }
                Node::Element(element) => {
                    // An element a later stage dropped has no node, and
                    // shows nothing.
                    let Some(node) = kids.element(element) else {
                        continue;
                    };
                    self.inline_element(element, node, out, anchored);
                }
                Node::Slot(_) | Node::Rule(_) => {}
            }
        }
    }

    /// Collects an inline element: its text comes from its instance.
    fn inline_element<'a>(
        &mut self,
        element: &'a Element,
        node: &'a StyledNode,
        out: &mut Builder,
        anchored: &mut Vec<Anchored<'a>>,
    ) {
        // A node without a location, such as generated text, is in the
        // instance around it.
        let within = if node.location == Location::DETACHED {
            out.within
        } else {
            node.location
        };
        let outer = std::mem::replace(&mut out.within, within);
        // An inline animation holds no drawing, so its states cannot share
        // a drawing's box, which is warned of (SPEC §10.3).
        if is_builtin(&element.name, "animate") {
            self.animation_states(element, node);
        }
        let reserved = self.check_reserve(element, node);
        // A quotation mark waiting before the element is written by its
        // first text, at its start, but is not what it shows.
        let quoted = out.quote.is_some();
        out.open.push(out.text.len());
        self.inline_instance(element, node, out, anchored);
        let start = out.open.pop().unwrap_or(out.text.len());
        let start = match out.text[start..].chars().next() {
            Some(mark) if quoted => start + mark.len_utf8(),
            _ => start,
        };
        // An element with a background, a border or padding draws its box
        // around its text (SPEC §7.2).
        if crate::layout::draws_box(&node.style, self.props) {
            out.boxes.push(TextBox {
                range: start..out.text.len(),
                span: element.span,
                location: within,
                element: element.name.clone(),
                style: node.style.clone(),
            });
        }
        // A dynamic element keeps the box `reserve` gives it, which what it
        // shows may not fill (SPEC §10.5).
        if let Some(reserved) = reserved {
            self.keep_box(element, node, out, start, &reserved);
        }
        out.within = outer;
    }

    fn inline_instance<'a>(
        &mut self,
        element: &'a Element,
        node: &'a StyledNode,
        out: &mut Builder,
        anchored: &mut Vec<Anchored<'a>>,
    ) {
        let style = &node.style;
        if !self.sized_by_width(&element.name) {
            self.check_width(element, style);
        }
        // A dynamic element whose `fallback` a stylesheet sets shows that
        // in place of its own (SPEC §10.5).
        match crate::runtime::static_fallback(
            self.db,
            self.build,
            element,
            style.value(self.props, builtin_id!("fallback")),
        ) {
            crate::runtime::Shown::Own => {}
            crate::runtime::Shown::Nothing => return,
            crate::runtime::Shown::Text(text) => {
                out.push_part(&text, style, element.span, TextSource::WHOLE, false);
                return;
            }
        }
        if element.kind == ElementKind::Inline
            && node.template.as_ref().is_some_and(|t| t.backdrop.is_some())
            && self.reported.insert("backdrop-inline".into())
        {
            // A backdrop draws behind a block's box (SPEC §5.3); an inline
            // element has none.
            diag::report(
                self.db,
                Diagnostic::warning(
                    element.span,
                    "an inline element has no box to draw a backdrop behind, so its template's \
                     backdrop is left out",
                )
                .with_hint("give the backdrop to the template of a block element"),
            );
        }
        if element.kind == ElementKind::Inline
            && let Some(expansion) = &node.template
            && expansion.body.is_some()
        {
            let owner = self.own(element);
            let placed = std::mem::take(&mut self.placed);
            if let Some(header) = &expansion.header {
                self.inline_pieces(element, node, &header.items, out, anchored);
            }
            if let Some(body) = &expansion.body {
                self.inline_pieces(element, node, body, out, anchored);
            }
            self.placed = placed;
            self.owner = owner;
            return;
        }
        let role = self.role(element, style);
        // A block placed in the margin from inside a note, a cell or a
        // float is collected, or refused, as a block there.
        let page_note = is_builtin(&element.name, "footnote")
            || role == LayoutRole::Margin
                && (element.kind == ElementKind::Note
                    || !(self.in_note || self.in_table_cell() || self.in_float()));
        match element.kind {
            ElementKind::Inline => {}
            // A footnote: its marker here, its blocks at the foot of the
            // page.
            // A footnote Resolve left out has no marker, note or number
            // (SPEC §7.8, D-350-1); the space after it goes, so that the
            // spaces around it make one.
            _ if page_note && self.resolution.is_left_out(element.location) => {
                self.left_out_note = out.text.is_empty() || out.text.ends_with(' ');
                return;
            }
            // A sidenote is anchored as a footnote is: layout sets it in
            // the margin column, or at the page's foot where the page has
            // none wide enough (SPEC §7.6).
            _ if page_note => {
                if self.in_note {
                    self.note_in_note(element, role == LayoutRole::Margin);
                }
                let index = self.notes.len();
                self.notes.push(None);
                self.continued.push(None);
                let marker = self
                    .resolution
                    .marker(element.location)
                    .filter(|m| m.part.is_none())
                    .map(|m| m.text.trim_end_matches(crate::resolve::NBSP))
                    .filter(|text| !text.is_empty());
                // A quotation mark before the anchor is not part of it.
                out.flush_quote(Some(
                    marker.and_then(|t| t.chars().next()).unwrap_or(OBJECT),
                ));
                let start = out.text.len();
                match marker {
                    Some(text) => out.marker(text, node.marker_style(), element.span),
                    None => out.anchor(style, element, node.location),
                }
                out.anchors.push(TextAnchor {
                    range: start..out.text.len(),
                    note: index,
                });
                anchored.push((element, node, Some(index)));
                return;
            }
            // A note or float anchored here: its content is blocks.
            _ => {
                out.anchor(style, element, node.location);
                anchored.push((element, node, None));
                return;
            }
        }
        if let Some(text) = raw_text(element) {
            out.raw(text, style, element.span);
            return;
        }
        // A total shows the sum Resolve gave it (SPEC §4.5), and a
        // component's aggregate its value (D-72-1).
        let value = match self.resolution.query(element.location).map(|q| &q.result) {
            Some(crate::resolve::QueryResult::Total(text)) => Some(text.as_str()),
            _ => None,
        };
        // What an entry of a list shows of its instance (D-1328-1).
        if is_builtin(&element.name, crate::model::listed::LIST_VALUE) {
            let result = self.resolution.query(element.location);
            if let Some(crate::resolve::QueryResult::Value(pieces)) = result.map(|q| &q.result) {
                let pieces = pieces.clone();
                self.title_pieces(&pieces, element, node, out);
            }
            return;
        }
        let aggregate = || {
            element.name.namespace.as_ref().is_some_and(|namespace| {
                crate::db::component_host(self.db, self.project)
                    .as_ref()
                    .and_then(|host| {
                        host.components()
                            .find(|c| &c.manifest.namespace() == namespace)
                    })
                    .is_some_and(|c| c.aggregate_decl(element.name.name.as_str()).is_some())
            })
        };
        if value.is_some() || is_builtin(&element.name, "total") || aggregate() {
            let text = value.unwrap_or(UNRESOLVED);
            out.push_part(text, style, element.span, TextSource::WHOLE, false);
            return;
        }
        // A number a script shows, in the format of its text's language
        // (SPEC §4.4, D-575-2).
        if let Some(number) = eval::script_number(element) {
            let lang = self.settings(style, element.span).lang;
            let marker = style.value(self.props, builtin_id!("decimal-marker"));
            let format = crate::locale::number_format(&lang, marker);
            let text = crate::locale::number_text(&number, &format);
            out.push_part(&text, style, element.span, TextSource::WHOLE, false);
            return;
        }
        // A date a script shows, in the long form of its text's language
        // (SPEC §4.4, #716).
        if let Some(date) = eval::script_date(element) {
            let lang = self.settings(style, element.span).lang;
            let text = crate::locale::date_form(date, &lang, "long").expect("the long form exists");
            out.push_part(&text, style, element.span, TextSource::WHOLE, false);
            return;
        }
        // A horizontal space (SPEC §4.2): a space as wide as it says.
        if is_builtin(&element.name, eval::HSPACE) {
            self.gap(element, style, out);
            return;
        }
        // A reference shows the text Resolve gave it.
        if is_builtin(&element.name, "ref") {
            let text = self
                .resolution
                .reference(element.location)
                .map_or(UNRESOLVED, |r| r.text.as_str());
            out.push_part(text, style, element.span, TextSource::WHOLE, false);
            return;
        }
        // A component's inline reference text, such as a citation, shows
        // the text Resolve set (SPEC §3.2, D-1586-1).
        if let Some(text) = self.resolution.reference_text(element) {
            out.push_part(text, style, element.span, TextSource::WHOLE, false);
            return;
        }
        // A link without text shows its address; one with text sets it as
        // any inline element's body. The PDF writer finds a link's glyphs
        // by its instance and those inside it (SPEC §11.1).
        if is_builtin(&element.name, "link")
            && !matches!(element.field(BODY), Some(eval::Value::Content(body)) if !body.is_empty())
            && let Some(text) = crate::model::link_text(self.db, self.build, element)
        {
            out.push(&text, style, element.span);
            return;
        }
        if let Some(eval::Value::Content(body)) = element.field(BODY) {
            let mut body_kids = StyledChildren::new(node);
            let owner = self.own(element);
            self.inline(body, style, element.span, &mut body_kids, out, anchored);
            self.owner = owner;
            return;
        }
        // Inline math: an object for each of its chunks, between which a
        // line may break, which math layout sizes.
        if let Some(formula) = self.formula(element, node, false) {
            let chunks = folio_math::layout::inline_chunks(&self.maths[formula].formula);
            for chunk in 0..chunks {
                out.object_with(
                    style,
                    element,
                    node.location,
                    Some(MathChunk { formula, chunk }),
                    None,
                );
            }
            return;
        }
        // An image: an object layout will size.
        if is_image(&element.name) {
            self.image_object(style, element, node, out);
            return;
        }
        // A pause shows nothing: it marks where its slide's next step
        // starts (SPEC §10.1), which the paragraph records.
        if is_builtin(&element.name, "pause") {
            // A quotation mark written before the pause and still waiting
            // for its form stands before it once it is written.
            if out.quote.is_some() {
                out.quoted_pauses.push(out.pauses.len());
            }
            out.pauses.push((out.text.len(), node.location));
            return;
        }
        self.not_laid_out(element);
        out.anchor(style, element, node.location);
    }

    /// Collects a horizontal space (`#h(18pt)`, SPEC §4.2): one space
    /// character, which a line may break at and drops at its end as it does
    /// a word space, set as wide as the element says. One that is not
    /// `breakable`, or that starts a line its author started, is a no-break
    /// space, which stays.
    fn gap(&mut self, element: &Element, style: &ComputedStyle, out: &mut Builder) {
        let Some(eval::Value::Length(amount)) = element.field("amount") else {
            return;
        };
        let font = match style.value(self.props, builtin_id!("font-size")) {
            Some(Value::Length(size)) => *size,
            _ => Abs::pt(11.0),
        };
        let sizes = crate::style::Sizes {
            font,
            root: style.root_size(),
        };
        let declared = crate::style::Declared::Value(eval::Value::Length(*amount));
        let width = match crate::style::compute_sized(&declared, sizes) {
            Ok(Value::Length(width)) if width >= Abs::zero() => width,
            result => {
                let message = match result {
                    Err(message) => message,
                    _ => "this horizontal space is negative at the font size of its text, so it \
                          has no width"
                        .into(),
                };
                let key = eco_format!("h:{:?}", element.span);
                self.report_once(key, Diagnostic::warning(element.span, message));
                Abs::zero()
            }
        };
        let breakable = !matches!(element.field("breakable"), Some(eval::Value::Bool(false)));
        out.gap(width, breakable, style, element.span);
    }
}

/// The text of a `raw` element without the line breaks it ends with.
pub(super) fn raw_text(element: &Element) -> Option<&str> {
    if !is_builtin(&element.name, "raw") {
        return None;
    }
    let Some(eval::Value::Str(text)) = element.field("text") else {
        return None;
    };
    Some(text.trim_end_matches('\n'))
}
