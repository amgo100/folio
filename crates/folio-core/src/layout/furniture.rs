//! Page furniture (SPEC §7.1): what a page prints apart from its flow. A
//! page's header is set in its top margin and its footer in its bottom
//! margin, each as wide as the body and centred in its margin's height,
//! and a page of the `blank` master prints its `content` in its body. The
//! `content` of each is text, `page-number()` (D-77-4) and `page-count()`
//! (D-1330-1), set with the page's number and the build's count of pages
//! (furniture that prints a count is set once every page is laid out), in the style of `page header`, `page footer` or the
//! page, as one paragraph that breaks into lines at the region's width.
//! Furniture is drawn as an artifact: it is not part of the document's
//! structure (§11.1).

use ecow::{EcoString, eco_format};
use folio_component::{Abs, Fragment, FragmentItem, Name, PageView, Point, Size, Value};

use super::flow::{Caches, Flow, Leaf, Sizes};
use super::master::{PageMaster, Region};
use super::math::Maths;
use super::set::set_line;
use crate::component::ComponentHost;
use crate::fonts::Fonts;
use crate::style::{ComputedStyle, MasterStyle, Properties};
use crate::text::Text;

/// Gives the text of furniture: a style, the part it is of (`None` for
/// the page) and the text, set in fonts and shaped.
pub(super) type Furnish<'a> = dyn Fn(&ComputedStyle, Option<&Name>, &str) -> Option<&'a Text> + 'a;

/// Calls a component's furniture function for a page: the core's own
/// call for a native component, and for a package a function of the
/// package that the evaluator runs (SPEC §3.4, #1562).
pub(super) type CallFurniture<'a> =
    dyn Fn(&folio_component::Registered, &str, &PageView) -> Option<EcoString> + 'a;

/// What sets furniture on pages.
pub(super) struct Furnisher<'a, 'f> {
    pub furnish: &'a Furnish<'f>,
    pub props: &'a Properties,
    pub fonts: &'a Fonts,
    pub caches: Caches<'a>,
    /// The components in use, whose furniture functions `content` calls
    /// (SPEC §3.2).
    pub host: Option<&'a ComponentHost>,
    /// How a furniture function is called; the component's own call when
    /// `None`.
    pub call: Option<&'a CallFurniture<'f>>,
}

impl Furnisher<'_, '_> {
    /// The furniture of the page `page` shows (its number counted from 1,
    /// and its running marks), of a master and its style, in a document of
    /// `count` pages (`None` where it is not known), as a group in the
    /// page's coordinates; `blank` for a page of the `blank` master that
    /// padding adds, whose body prints the page's `content`. `None` when
    /// the page prints nothing apart from its flow.
    pub(super) fn furniture(
        &self,
        page: &PageView,
        count: Option<usize>,
        master: &PageMaster,
        style: &MasterStyle,
        blank: bool,
    ) -> Option<Fragment> {
        let mut group = Fragment::new(master.size);
        let header = Name::new("header").expect("a name");
        let footer = Name::new("footer").expect("a name");
        let mut any = false;
        for (part, part_style, region) in [
            (Some(&header), &style.header, Region::Header),
            (Some(&footer), &style.footer, Region::Footer),
            (None, &style.page, Region::Body),
        ] {
            if region == Region::Body && !blank {
                continue;
            }
            let Some(text) = content(part_style, self.props, page, count, self.host, self.call)
            else {
                continue;
            };
            let Some(text) = (self.furnish)(part_style, part, &text) else {
                continue;
            };
            let rect = master.region(region);
            let (items, height) = self.set(text, rect.size.width);
            if items.is_empty() {
                continue;
            }
            // Centred in the region's height (D-77-4), and kept on the page
            // where it is taller than its region.
            let y = (rect.origin.y + (rect.size.height - height) / 2.0)
                .min(master.size.height - height)
                .max(Abs::zero());
            let mut fragment = Fragment::new(Size::new(rect.size.width, height));
            for (pos, item) in items {
                fragment.push(pos, item);
            }
            group.push_fragment(Point::new(rect.origin.x, y), fragment);
            any = true;
        }
        group.artifact = true;
        any.then_some(group)
    }

    /// The items of furniture text set in lines `width` wide, from the
    /// top-left of its first line's box, and how tall its lines are.
    pub(super) fn set(&self, text: &Text, width: Abs) -> (Vec<(Point, FragmentItem)>, Abs) {
        let lines = super::lines_at(
            text,
            self.props,
            self.fonts,
            Maths::default(),
            self.caches.cache,
            self.caches.containers,
            width,
            &mut || {},
        )
        .lines;
        let flow = Flow::new(
            text,
            self.caches,
            &lines.paragraphs,
            &lines.slots,
            self.props,
            self.fonts,
            width,
            // Furniture is not broken across pages.
            Abs::pt(1e6),
            Sizes {
                inline: None,
                block: None,
                maths: &lines.maths,
            },
            &lines.grids,
            &[],
            &mut || {},
        );
        let mut items = Vec::new();
        let mut y = Abs::zero();
        let mut first = true;
        for item in &flow.items {
            let Leaf::Paragraph(info) = &item.leaf else {
                continue;
            };
            for (l, line) in info.layout.lines.iter().enumerate() {
                if !first {
                    y += info.leading;
                }
                first = false;
                let baseline = y + line.ascent;
                set_line(info, l, baseline, &mut items);
                y = baseline + line.descent;
            }
        }
        (items, y)
    }
}

/// The text of a `content` value for `page`: its strings, the page's
/// number for each `page-number()`, the build's count of pages for each
/// `page-count()`, the text of the running marks that
/// `first-mark(..)` and `last-mark(..)` name (SPEC §7.8), and what the
/// furniture functions of the components in use give (§3.2). `None` for
/// `none` and for text that prints nothing.
fn content(
    style: &ComputedStyle,
    props: &Properties,
    page: &PageView,
    count: Option<usize>,
    host: Option<&ComponentHost>,
    call: Option<&CallFurniture<'_>>,
) -> Option<EcoString> {
    let value = style.value(props, super::builtin(props, "content"))?;
    let pieces = match value {
        Value::Array(items) => items.as_slice(),
        single => std::slice::from_ref(single),
    };
    let mut out = EcoString::new();
    for piece in pieces {
        match piece {
            Value::Str(text) => out.push_str(text),
            Value::Call(name, args) => match name.as_str() {
                "page-number" => out.push_str(&eco_format!("{}", page.number)),
                // Where the pages are not all laid out (D-1330-1).
                "page-count" => match count {
                    Some(count) => out.push_str(&eco_format!("{count}")),
                    None => out.push_str(crate::resolve::UNRESOLVED),
                },
                which @ ("first-mark" | "last-mark") => {
                    let Some(element) = args.first().and_then(mark_name) else {
                        continue;
                    };
                    let mark = if which == "first-mark" {
                        page.first_mark(&element)
                    } else {
                        page.last_mark(&element)
                    };
                    if let Some(mark) = mark {
                        out.push_str(&mark.text);
                    }
                }
                function => {
                    // The component a qualified call names (SPEC §3.2),
                    // or else the first component in use that declares it.
                    let namespace = crate::component::furniture_namespace(args);
                    let text = host
                        .into_iter()
                        .flat_map(ComponentHost::components)
                        .filter(|c| namespace.is_none_or(|n| &c.manifest.namespace() == n))
                        .find_map(|c| {
                            c.declarations
                                .furniture
                                .iter()
                                .any(|f| f.name.as_str() == function)
                                .then(|| match call {
                                    Some(call) => call(c, function, page),
                                    None => c.furniture(function, page),
                                })
                                .flatten()
                        });
                    if let Some(text) = text {
                        out.push_str(&text);
                    }
                }
            },
            _ => {}
        }
    }
    // A separator beside a function that printed nothing is dropped.
    let out: EcoString = out.trim().into();
    (!out.is_empty()).then_some(out)
}

/// Whether pages of `styled` print how many pages the build has: a
/// header, footer or `blank` page of one of its masters calls
/// `page-count()` in its `content` (D-1330-1).
pub(crate) fn counts_pages(styled: &crate::style::Styled) -> bool {
    let props = &styled.properties;
    let content = super::builtin(props, "content");
    let count =
        |value: &Value| matches!(value, Value::Call(name, _) if name.as_str() == "page-count");
    styled.masters.iter().any(|m| {
        [&m.header, &m.footer, &m.page].into_iter().any(|style| {
            style
                .value(props, content)
                .is_some_and(|value| match value {
                    Value::Array(items) => items.iter().any(count),
                    single => count(single),
                })
        })
    })
}

/// The element a mark function names: `section`, `heading` or a string
/// such as `"exam.question"`.
fn mark_name(value: &Value) -> Option<EcoString> {
    match value {
        Value::Keyword(name) => Some(name.as_str().into()),
        Value::Str(name) => Some(name.clone()),
        _ => None,
    }
}
