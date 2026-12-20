//! Inspector forms and the insert menu from element schemas and the
//! components' editor affordances (SPEC §3.2, §12.4).
//!
//! [`form`] turns what [`crate::inspect::inspect`] answers into the form
//! an inspector shows: a widget per field, from the field's type or the
//! widget its component declares (a question's marks as a spinner from
//! zero in whole marks), with a label and help text in the editor's
//! language, the drag handles of the element's box and the grid drags
//! snap to. Every field is edited through `set_field` and `remove_field`,
//! a field given by position included.
//!
//! [`insert_menu`] lists what the insert menu offers: every element a
//! call can make ([`crate::inspect::insertable`]), with its required
//! fields written with placeholders, and the components' ready-made
//! entries (a question with two parts), each as the fields and body of an
//! `insert_element` operation, with the elements named as the project's
//! files name them.

use std::collections::HashMap;

use ecow::{EcoString, eco_format};
use folio_component::{
    AffordanceDecl, Edge, ElementKind, LocaleString, Name, QualifiedName, Registered, Steps, Widget,
};

use crate::World;
use folio_syntax::ast;
use folio_syntax::{LinkedNode, SyntaxKind, SyntaxNode};

use crate::inspect::{BodyShape, Inspection, Written};

/// A field of an inspector's form.
#[derive(Debug, Clone, PartialEq)]
pub struct FormField {
    /// The field's name, which edit operations take.
    pub name: EcoString,
    /// What the form labels it with: the component's word in the
    /// editor's language, or the name.
    pub label: EcoString,
    /// What the form says beside it, if anything.
    pub help: Option<EcoString>,
    /// The widget that edits it.
    pub widget: FormWidget,
    /// Its type, as a declaration writes it (`int`, `choice("a", "b")`).
    pub ty: String,
    /// Its default value as source text; `None` for a required field.
    pub default: Option<String>,
    /// Whether a call must give it.
    pub required: bool,
    /// The value the call writes, if it writes one.
    pub written: Option<Written>,
    /// Whether the value written is one expression on one line, without
    /// blocks or comments, which a formula box holds where the widget
    /// cannot show it (#160).
    pub expression: bool,
}

/// An item of a tuple or a dictionary a call writes (#160).
#[derive(Debug, Clone, PartialEq)]
pub struct FormItem {
    /// Its name, in a dictionary.
    pub name: Option<EcoString>,
    /// Its value as written: one expression on one line.
    pub text: EcoString,
}

/// A widget of an inspector's form.
#[derive(Debug, Clone, PartialEq)]
pub enum FormWidget {
    /// A box for a number, with buttons that step it where `spinner`.
    Number {
        /// Whether buttons step it.
        spinner: bool,
        /// The least value.
        min: Option<f64>,
        /// The greatest value.
        max: Option<f64>,
        /// The step: 1 for an `int`, else any where `None`.
        step: Option<f64>,
    },
    /// A slider over a range.
    Slider {
        /// The least value.
        min: Option<f64>,
        /// The greatest value.
        max: Option<f64>,
        /// The step.
        step: f64,
    },
    /// A switch.
    Toggle,
    /// A menu of choices.
    Choice(Vec<EcoString>),
    /// A box for a string, of one line or several.
    Text {
        /// Whether it has several lines.
        multiline: bool,
    },
    /// A box for markup, written as a content block (`[..]`).
    Content {
        /// Whether it has several lines.
        multiline: bool,
    },
    /// A picker of the document's labels.
    Label,
    /// A function: its parameters and its body, edited apart, the body as
    /// an expression, or on the page where it is a content block (the
    /// closure of `#animate`, `#live` and a plot's `fn:`; #160).
    Function {
        /// The parameters as the call writes them: a lone name, or what
        /// stands between the parentheses; `None` where the call does not
        /// write the field as a closure (`fn: height`) or not at all.
        params: Option<EcoString>,
        /// The body as written, where `params` is.
        body: Option<EcoString>,
        /// Whether the body is a content block (`t => [..]`), whose
        /// content is edited on the page.
        content: bool,
    },
    /// A picker of the project's data files (#160): the field written as
    /// the call that reads one, `csv("assets/ranges.csv")`.
    DataFile {
        /// The file the call reads, where the field is written as such a
        /// call; `None` where it is not written, or written otherwise
        /// (then edited as source).
        path: Option<EcoString>,
        /// The reader the call names: `csv`, `json`, `toml`, `yaml` or
        /// `read`.
        reader: Option<EcoString>,
        /// What the call writes after the path, as written: `, format:
        /// "x"`; empty where nothing.
        rest: EcoString,
        /// Whether the field is written otherwise than as a reader's call:
        /// the host shows its source.
        other: bool,
        /// Whether the reader is the call's own, not chosen by the file's
        /// extension: a field no component declared a picker for, which
        /// lists only the files that reader takes, so that its value keeps
        /// its kind.
        fixed: bool,
    },
    /// The items of a tuple or a dictionary the call writes (`(0, 16,
    /// "x", "m")`, `(angle: 30)`), each a formula (#160).
    Items {
        /// Its items, in order.
        items: Vec<FormItem>,
        /// Whether it is a dictionary, whose items are named.
        dict: bool,
    },
    /// A box for any other value, as script source.
    Source,
    /// Not shown.
    Hidden,
}

impl FormWidget {
    /// Its kind's name, as hosts read it: `number`, `slider`, `toggle`,
    /// `choice`, `text`, `content`, `label`, `function`, `data-file`,
    /// `items`, `source` or `hidden`.
    pub fn kind(&self) -> &'static str {
        match self {
            Self::Number { .. } => "number",
            Self::Slider { .. } => "slider",
            Self::Toggle => "toggle",
            Self::Choice(_) => "choice",
            Self::Text { .. } => "text",
            Self::Content { .. } => "content",
            Self::Label => "label",
            Self::Function { .. } => "function",
            Self::DataFile { .. } => "data-file",
            Self::Items { .. } => "items",
            Self::Source => "source",
            Self::Hidden => "hidden",
        }
    }
}

/// A drag handle on an edge of an element's box.
#[derive(Debug, Clone, PartialEq)]
pub struct FormHandle {
    /// The field it sets.
    pub field: EcoString,
    /// The edge: `top`, `right`, `bottom` or `left`.
    pub edge: &'static str,
    /// The least value.
    pub min: Option<f64>,
    /// The greatest value.
    pub max: Option<f64>,
    /// The step.
    pub step: f64,
    /// The length in points dragged that changes the field by one, where
    /// it does not grow in proportion to the box.
    pub per: Option<f64>,
}

/// What an inspector shows to edit an element: its fields' widgets, its
/// drag handles and its snapping grid.
#[derive(Debug, Clone, PartialEq)]
pub struct Form {
    /// The element's fields in the order shown: those its component
    /// orders first, then the rest in its schema's order.
    pub fields: Vec<FormField>,
    /// The handles of its box.
    pub handles: Vec<FormHandle>,
    /// The grid drags inside its box snap to, its columns and rows apart
    /// in points.
    pub grid: Option<(f64, f64)>,
}

/// The component that declares an element, if a component does.
fn component_of<'a>(world: &'a World, name: &QualifiedName) -> Option<&'a Registered> {
    let namespace = name.namespace.as_ref()?;
    let host = folio_core::db::component_host(world.db(), world.project()).as_ref()?;
    host.components()
        .find(|c| c.manifest.namespace() == *namespace)
}

/// The text of a locale string in a language: its own, its primary
/// language's, English's, or any.
fn word<'a>(strings: &'a [LocaleString], key: &Name, lang: &str) -> Option<&'a EcoString> {
    let of = || strings.iter().filter(|s| s.key == *key);
    let primary = lang.split('-').next().unwrap_or(lang);
    of().find(|s| s.lang.eq_ignore_ascii_case(lang))
        .or_else(|| of().find(|s| s.lang.eq_ignore_ascii_case(primary)))
        .or_else(|| of().find(|s| s.lang.eq_ignore_ascii_case("en")))
        .or_else(|| of().next())
        .map(|s| &s.text)
}

fn bounds(steps: &Steps) -> (Option<f64>, Option<f64>, f64) {
    (
        steps.min.map(|s| s.get()),
        steps.max.map(|s| s.get()),
        steps.step.get(),
    )
}

/// The widget a field's type gets, as [`crate::inspect::Field::ty`]
/// writes it.
fn widget_of_type(ty: &str) -> FormWidget {
    match ty {
        "int" => FormWidget::Number {
            spinner: false,
            min: None,
            max: None,
            step: Some(1.0),
        },
        "number" => FormWidget::Number {
            spinner: false,
            min: None,
            max: None,
            step: None,
        },
        "bool" => FormWidget::Toggle,
        "str" => FormWidget::Text { multiline: false },
        "content" => FormWidget::Content { multiline: false },
        "ref" => FormWidget::Label,
        "function" => FormWidget::Function {
            params: None,
            body: None,
            content: false,
        },
        _ => match choices(ty) {
            Some(choices) => FormWidget::Choice(choices),
            None => FormWidget::Source,
        },
    }
}

/// Whether `text` is one expression on one line, without content or code
/// blocks or comments: a formula a box holds (#160).
pub fn one_line_expression(text: &str) -> bool {
    fn blocks(node: &SyntaxNode) -> bool {
        matches!(
            node.kind(),
            SyntaxKind::ContentBlock
                | SyntaxKind::CodeBlock
                | SyntaxKind::LineComment
                | SyntaxKind::BlockComment
        ) || node.children().any(blocks)
    }
    if text.trim().is_empty() || text.contains('\n') {
        return false;
    }
    let root = folio_syntax::parse_code(text);
    if !root.errors_and_warnings().0.is_empty() || blocks(&root) {
        return false;
    }
    root.children().filter(|c| !c.kind().is_trivia()).count() == 1
}

/// An items widget for the value a call writes where it is a tuple or a
/// dictionary of formulas (`(0, 16, "x", "m")`, `(angle: 30)`), else none:
/// not a spread, a computed key, an empty one or one over several lines.
fn items_widget(written: Option<&Written>) -> Option<FormWidget> {
    let written = written?;
    if written.text.contains('\n') {
        return None;
    }
    let root = folio_syntax::parse_code(&written.text);
    if !root.errors_and_warnings().0.is_empty() {
        return None;
    }
    let root = LinkedNode::new(&root);
    let mut top = root.children().filter(|c| !c.kind().is_trivia());
    let (Some(value), None) = (top.next(), top.next()) else {
        return None;
    };
    let dict = match value.kind() {
        SyntaxKind::Array => false,
        SyntaxKind::Dict => true,
        _ => return None,
    };
    let text_of = |node: &LinkedNode<'_>| -> Option<EcoString> {
        let text = written.text[node.range()].trim();
        one_line_expression(text).then(|| text.into())
    };
    let mut items = Vec::new();
    for child in value.children() {
        match child.kind() {
            SyntaxKind::LeftParen
            | SyntaxKind::RightParen
            | SyntaxKind::Comma
            | SyntaxKind::Colon => {}
            // Written again item by item, a comment would be lost.
            SyntaxKind::LineComment | SyntaxKind::BlockComment => return None,
            kind if kind.is_trivia() => {}
            SyntaxKind::Named if dict => {
                // `name: value`: the name first, the value last; a
                // comment around the colon would be lost too.
                if child
                    .children()
                    .any(|c| matches!(c.kind(), SyntaxKind::LineComment | SyntaxKind::BlockComment))
                {
                    return None;
                }
                let mut parts = child.children().filter(|c| !c.kind().is_trivia());
                let name = parts.next().filter(|n| n.kind() == SyntaxKind::Ident)?;
                let value = parts.next_back()?;
                items.push(FormItem {
                    name: Some(name.get().leaf_text().clone()),
                    text: text_of(&value)?,
                });
            }
            _ if dict => return None,
            SyntaxKind::Spread | SyntaxKind::Named | SyntaxKind::Keyed => return None,
            _ => items.push(FormItem {
                name: None,
                text: text_of(&child)?,
            }),
        }
    }
    (!items.is_empty()).then_some(FormWidget::Items { items, dict })
}

/// Whether a field of type `ty`, as an inspection writes it, takes data a
/// file gives: `any`, an array or a dictionary.
fn takes_data(ty: &str) -> bool {
    ty == "any" || ty.starts_with("array") || ty.starts_with("dict")
}

/// The readers of data files a picker writes (SPEC §4.4).
const READERS: [&str; 5] = ["csv", "json", "toml", "yaml", "read"];

/// The reader a data file's extension takes: `csv` for `.csv`, `yaml` for
/// `.yaml` and `.yml`, and so on; `read`, which gives the text, for any
/// other.
pub fn reader_for(path: &str) -> &'static str {
    let extension = path
        .rsplit_once('.')
        .map(|(_, e)| e.to_ascii_lowercase())
        .unwrap_or_default();
    match extension.as_str() {
        "csv" => "csv",
        "json" => "json",
        "toml" => "toml",
        "yaml" | "yml" => "yaml",
        _ => "read",
    }
}

/// A data-file widget for the value a call writes where it is one call of
/// a reader with a string literal first (`csv("assets/ranges.csv")`), else
/// none.
fn data_file_widget(written: Option<&Written>) -> Option<FormWidget> {
    let written = written?;
    let root = folio_syntax::parse_code(&written.text);
    if !root.errors_and_warnings().0.is_empty() {
        return None;
    }
    let root = LinkedNode::new(&root);
    let mut items = root.children().filter(|c| !c.kind().is_trivia());
    let (Some(call), None) = (items.next(), items.next()) else {
        return None;
    };
    let ast::Expr::Ident(reader) = call.cast::<ast::FuncCall<'_>>()?.callee() else {
        return None;
    };
    let reader = READERS.into_iter().find(|r| *r == reader.get().as_str())?;
    let args = call.children().find(|c| c.kind() == SyntaxKind::Args)?;
    let mut inside = args.children().filter(|c| !c.kind().is_trivia());
    // `(`, the path as a string literal, and what follows it up to `)`;
    // not a trailing content block (`csv("a")[..]`).
    inside
        .next()
        .filter(|c| c.kind() == SyntaxKind::LeftParen)?;
    let path_node = inside.next()?;
    let path = path_node.cast::<ast::Str<'_>>()?.get();
    let close = args
        .children()
        .next_back()
        .filter(|c| c.kind() == SyntaxKind::RightParen)?;
    let rest = written.text[path_node.range().end..close.range().start].trim_end();
    Some(FormWidget::DataFile {
        path: Some(path),
        reader: Some(reader.into()),
        rest: rest.into(),
        other: false,
        fixed: false,
    })
}

/// A function widget for the value a call writes: its parameters and body
/// where it is one closure (`x => x * x`, `(a, b) => [..]`), else none.
fn closure_widget(written: Option<&Written>) -> FormWidget {
    let none = FormWidget::Function {
        params: None,
        body: None,
        content: false,
    };
    let Some(written) = written else {
        return none;
    };
    let root = folio_syntax::parse_code(&written.text);
    if !root.errors_and_warnings().0.is_empty() {
        return none;
    }
    let root = LinkedNode::new(&root);
    let mut items = root.children().filter(|c| !c.kind().is_trivia());
    let (Some(closure), None) = (items.next(), items.next()) else {
        return none;
    };
    // A closure without a name: `let f(x) = ..` is no field's value.
    if closure.kind() != SyntaxKind::Closure
        || closure
            .children()
            .any(|c| c.kind() == SyntaxKind::Ident && c.index() == 0)
    {
        return none;
    }
    let text = &written.text;
    let Some(params) = closure.children().find(|c| c.kind() == SyntaxKind::Params) else {
        return none;
    };
    let Some(body) = closure.children().rfind(|c| !c.kind().is_trivia()) else {
        return none;
    };
    let params = text[params.range()].trim();
    let params = params
        .strip_prefix('(')
        .and_then(|p| p.strip_suffix(')'))
        .unwrap_or(params);
    // The form's one line cannot hold parameters over several lines or
    // with a comment: those stay with the source.
    // Nor can it tell a destructured parameter, `((a, b)) => ..`, from
    // parameters typed in their parentheses.
    if params.contains('\n')
        || params.contains("//")
        || params.contains("/*")
        || params.trim_start().starts_with('(')
    {
        return none;
    }
    FormWidget::Function {
        params: Some(params.trim().into()),
        body: Some(text[body.range()].into()),
        content: body.kind() == SyntaxKind::ContentBlock,
    }
}

/// The choices of a `choice("a", "b")` type.
fn choices(ty: &str) -> Option<Vec<EcoString>> {
    let inner = ty.strip_prefix("choice(")?.strip_suffix(')')?;
    let mut out = Vec::new();
    let mut rest = inner;
    while let Some(start) = rest.find('"') {
        let after = &rest[start + 1..];
        let end = after.find('"')?;
        out.push(after[..end].into());
        rest = &after[end + 1..];
    }
    Some(out)
}

/// The widget a field gets: the one its component declares, or its type's.
fn widget(ty: &str, declared: Option<&Widget>) -> FormWidget {
    let of_type = widget_of_type(ty);
    match declared {
        Some(Widget::Spinner(steps)) => {
            let (min, max, step) = bounds(steps);
            FormWidget::Number {
                spinner: true,
                min,
                max,
                step: Some(step),
            }
        }
        Some(Widget::Slider(steps)) => {
            let (min, max, step) = bounds(steps);
            FormWidget::Slider { min, max, step }
        }
        Some(Widget::Toggle) => FormWidget::Toggle,
        Some(Widget::Choice) => of_type,
        Some(Widget::Text | Widget::Multiline) => {
            let multiline = matches!(declared, Some(Widget::Multiline));
            match of_type {
                FormWidget::Content { .. } => FormWidget::Content { multiline },
                _ => FormWidget::Text { multiline },
            }
        }
        Some(Widget::Label) => FormWidget::Label,
        Some(Widget::Hidden) => FormWidget::Hidden,
        Some(Widget::DataFile) => FormWidget::DataFile {
            path: None,
            reader: None,
            rest: EcoString::new(),
            other: false,
            fixed: false,
        },
        _ => of_type,
    }
}

/// The form an inspector shows for an element that
/// [`crate::inspect::inspect`] found, its words in language `lang` (a
/// BCP 47 tag; English where the component has none in it).
pub fn form(world: &World, inspection: &Inspection, lang: &str) -> Form {
    let component = component_of(world, &inspection.element.name);
    let decl: Option<&AffordanceDecl> =
        component.and_then(|c| c.affordances(inspection.element.name.name.as_str()));
    let strings: &[LocaleString] = component.map_or(&[], |c| &c.declarations.locale_strings);
    let declared = |name: &str| decl.and_then(|d| d.field(name));
    // The fields of the schema, those the component orders first, then
    // the universal fields the call writes (`id`, `steps`, …), edited as
    // source; but `class`, which an inspector edits apart.
    let mut schema: Vec<_> = inspection
        .fields
        .iter()
        .filter(|f| f.ty != "universal" || (f.written.is_some() && f.name != "class"))
        .collect();
    if let Some(decl) = decl {
        let rank = |name: &str| {
            decl.fields
                .iter()
                .position(|f| f.field.as_str() == name)
                .unwrap_or(usize::MAX)
        };
        schema.sort_by_key(|f| rank(&f.name));
    }
    let fields = schema
        .into_iter()
        .map(|field| {
            let affordance = declared(&field.name);
            let label = affordance
                .and_then(|a| a.label.as_ref())
                .and_then(|key| word(strings, key, lang))
                .cloned()
                .unwrap_or_else(|| field.name.clone());
            let help = affordance
                .and_then(|a| a.help.as_ref())
                .and_then(|key| word(strings, key, lang))
                .cloned();
            let widget = match widget(&field.ty, affordance.map(|a| &a.widget)) {
                FormWidget::Function { .. } => closure_widget(field.written.as_ref()),
                FormWidget::DataFile { .. } => {
                    data_file_widget(field.written.as_ref()).unwrap_or(FormWidget::DataFile {
                        path: None,
                        reader: None,
                        rest: EcoString::new(),
                        other: field.written.is_some(),
                        fixed: false,
                    })
                }
                // A field of plain data written as a structured reader's
                // call of a file picks another file that reader takes.
                FormWidget::Source if takes_data(&field.ty) => {
                    match data_file_widget(field.written.as_ref()) {
                        Some(FormWidget::DataFile {
                            path,
                            reader: Some(reader),
                            rest,
                            other,
                            ..
                        }) if reader != "read" => FormWidget::DataFile {
                            path,
                            reader: Some(reader),
                            rest,
                            other,
                            fixed: true,
                        },
                        _ => items_widget(field.written.as_ref()).unwrap_or(FormWidget::Source),
                    }
                }
                // A tuple or dictionary written item by item.
                FormWidget::Source => {
                    items_widget(field.written.as_ref()).unwrap_or(FormWidget::Source)
                }
                other => other,
            };
            FormField {
                name: field.name.clone(),
                label,
                help,
                widget,
                ty: field.ty.clone(),
                default: field.default.clone(),
                required: field.required,
                written: field.written.clone(),
                expression: field
                    .written
                    .as_ref()
                    .is_some_and(|w| one_line_expression(&w.text)),
            }
        })
        .collect();
    let handles = decl
        .map(|d| {
            d.handles
                .iter()
                .map(|h| {
                    let (min, max, step) = bounds(&h.steps);
                    FormHandle {
                        field: h.field.as_str().into(),
                        edge: match h.edge {
                            Edge::Top => "top",
                            Edge::Right => "right",
                            Edge::Bottom => "bottom",
                            _ => "left",
                        },
                        min,
                        max,
                        step,
                        per: h.per.map(|p| p.to_pt()),
                    }
                })
                .collect()
        })
        .unwrap_or_default();
    let grid = decl
        .and_then(|d| d.grid)
        .map(|g| (g.x.to_pt(), g.y.to_pt()));
    Form {
        fields,
        handles,
        grid,
    }
}

/// An entry of the insert menu: a call of an element, made by an
/// `insert_element` operation with its fields and body.
#[derive(Debug, Clone, Eq, PartialEq, Hash)]
pub struct MenuEntry {
    /// What the menu shows: the element's name, or a component entry's
    /// word in the editor's language (`Question with parts`).
    pub label: EcoString,
    /// Where it comes from: `built in`, `this project` or ``component
    /// `exam` ``.
    pub detail: EcoString,
    /// The component's name for the entry, for one of its entries; `None`
    /// for an element on its own.
    pub entry: Option<EcoString>,
    /// The element, as a call names it.
    pub element: EcoString,
    /// What kind of element it is.
    pub kind: ElementKind,
    /// The fields the call gives, each with its value as source text:
    /// the entry's, or an element's required fields with placeholders.
    pub fields: Vec<(EcoString, EcoString)>,
    /// The markup of its body, without brackets, for an element with a
    /// body; lines after the first start at the call's own indentation
    /// and are indented further by two spaces each level, so a host puts
    /// the indentation of the line it inserts at after each line break.
    pub body: Option<EcoString>,
    /// The fields the call must give, with their types.
    pub required: Vec<(EcoString, String)>,
    /// What its body holds.
    pub shape: BodyShape,
    /// Whether an insertion may wrap the selection in its body: not for an
    /// element whose body its component or function makes (a countdown, a
    /// control, `#live`, `#animate`), which takes no content.
    pub wraps: bool,
    /// For an entry that writes no element (a quantity, `#qty(..)`), the
    /// source it writes at the caret, `{value}` standing for the number
    /// selected, or `1`; the other fields then say nothing (#160).
    pub source: Option<EcoString>,
}

/// A value a field of a type may be written with, as source text, for a
/// call that must give it.
pub fn placeholder(ty: &str) -> EcoString {
    match ty {
        "int" | "number" => "0".into(),
        "str" => "\"\"".into(),
        "bool" => "false".into(),
        "content" => "[]".into(),
        "length" => "1em".into(),
        "duration" => "1s".into(),
        "color" => "rgb(\"000000\")".into(),
        "function" => "x => x".into(),
        _ => match choices(ty).and_then(|c| c.into_iter().next()) {
            Some(first) => eco_format!("\"{first}\""),
            None if ty.starts_with("array") => "()".into(),
            None if ty.starts_with("dictionary") => "(:)".into(),
            None => "none".into(),
        },
    }
}

/// A built-in element's required field as the insert menu writes it,
/// where a placeholder of its type would not evaluate: a step control
/// inserted shows its content from the next step (`+-`, SPEC §10.1), or
/// emphasises it on that step (`+`); a live region's and an animation's
/// functions make nothing until the user writes them.
fn builtin_value(element: &str, field: &str) -> Option<EcoString> {
    match (element, field) {
        ("only" | "uncover", "on") => Some("\"+-\"".into()),
        ("alert", "on") => Some("\"+\"".into()),
        // A live region of no inputs yet, and a second's animation, whose
        // functions the user then writes.
        ("live", "func") => Some("() => []".into()),
        ("animate", "func") => Some("t => []".into()),
        ("animate", "to") => Some("1s".into()),
        _ => None,
    }
}

/// The body a built-in element is inserted with, where an empty one would
/// not do: a drawing starts with a frame to draw in, as an empty drawing
/// has no size to open on the page (#160).
fn builtin_body(element: &str) -> Option<EcoString> {
    match element {
        "draw" => Some("\n  #shape(rect((0, 0), (8, 5)))\n".into()),
        _ => None,
    }
}

/// What the insert menu offers, its words in language `lang`: each
/// component's entries before its elements, in the order of
/// [`crate::inspect::insertable`], each element once, by the name a call
/// writes (unqualified where the lockfile binds it).
pub fn insert_menu(world: &World, lang: &str) -> Vec<MenuEntry> {
    let insertable = crate::inspect::insertable(world);
    // How a call names each component's element: as the menu names it.
    // An element offered both unqualified, as the lockfile binds it, and
    // qualified is called by its unqualified name, offered once.
    let short = |name: &EcoString| -> EcoString {
        name.rsplit_once('.')
            .map_or(name.clone(), |(_, n)| n.into())
    };
    let mut names: HashMap<(EcoString, EcoString), EcoString> = HashMap::new();
    for item in &insertable {
        names
            .entry((item.detail.clone(), short(&item.name)))
            .or_insert_with(|| item.name.clone());
    }
    let host = folio_core::db::component_host(world.db(), world.project()).as_ref();
    let mut out = Vec::new();
    let mut done: Vec<EcoString> = Vec::new();
    for item in &insertable {
        if names.get(&(item.detail.clone(), short(&item.name))) != Some(&item.name) {
            continue;
        }
        if !done.contains(&item.detail) {
            done.push(item.detail.clone());
            let component = host.and_then(|h| {
                h.components()
                    .find(|c| item.detail == eco_format!("component `{}`", c.name()))
            });
            if let Some(component) = component {
                out.extend(entries(component, &item.detail, &names, lang));
            }
        }
        out.push(MenuEntry {
            label: item.name.clone(),
            detail: item.detail.clone(),
            entry: None,
            element: item.name.clone(),
            kind: item.kind,
            fields: item
                .required
                .iter()
                .map(|(name, ty)| {
                    let value = (item.detail == "built in")
                        .then(|| builtin_value(&item.name, name))
                        .flatten()
                        .unwrap_or_else(|| placeholder(ty));
                    (name.clone(), value)
                })
                .collect(),
            body: (!matches!(item.body, BodyShape::None)).then(|| {
                (item.detail == "built in")
                    .then(|| builtin_body(&item.name))
                    .flatten()
                    .unwrap_or_default()
            }),
            required: item.required.clone(),
            shape: item.body.clone(),
            wraps: wraps(item, host),
            source: None,
        });
        if item.detail == "built in" && item.name == "heading" {
            out.push(deck_section(item, lang));
        }
    }
    // A quantity after the built-in elements, where a component in use
    // declares `qty`, as the `units` component does (D-1584-1).
    let qty = Name::new("qty").map(QualifiedName::unqualified);
    if let Some(component) = host
        .zip(qty)
        .and_then(|(host, qty)| host.math_function(&qty).ok())
        .map(|resolved| resolved.component.manifest.name.clone())
    {
        let at = out
            .iter()
            .rposition(|e| e.detail == "built in")
            .map_or(out.len(), |i| i + 1);
        out.insert(at, quantity(lang, eco_format!("component `{component}`")));
    }
    out
}

/// A heading between slides, which starts a deck section (SPEC §11.3,
/// D-1014-3): offered with the kind of a slide, so that an editor places it
/// after the slide it is in rather than in it.
fn deck_section(heading: &crate::inspect::Insertable, lang: &str) -> MenuEntry {
    let polish = lang.split(['-', '_']).next() == Some("pl");
    MenuEntry {
        label: if polish {
            "Sekcja prezentacji"
        } else {
            "Deck section"
        }
        .into(),
        detail: heading.detail.clone(),
        entry: Some("deck-section".into()),
        element: heading.name.clone(),
        kind: ElementKind::Slide,
        fields: Vec::new(),
        body: Some(
            if polish {
                "Tytuł sekcji"
            } else {
                "Section title"
            }
            .into(),
        ),
        required: heading.required.clone(),
        shape: heading.body.clone(),
        wraps: false,
        source: None,
    }
}

/// A quantity (SPEC §8.1): `#qty(1, "m")`, a function's call rather than
/// an element's, written as source at the caret (#160).
fn quantity(lang: &str, detail: EcoString) -> MenuEntry {
    let polish = lang.split(['-', '_']).next() == Some("pl");
    MenuEntry {
        label: if polish {
            "Wielkość z jednostką"
        } else {
            "Quantity"
        }
        .into(),
        detail,
        entry: Some("quantity".into()),
        element: "qty".into(),
        kind: ElementKind::Inline,
        fields: Vec::new(),
        body: None,
        required: Vec::new(),
        shape: BodyShape::None,
        wraps: false,
        source: Some("#qty({value}, \"m\")".into()),
    }
}

/// Whether an insertion of `item` may wrap the selection in its body: not
/// where the body is made for it (SPEC §10.5, §10.3, §10.6).
fn wraps(
    item: &crate::inspect::Insertable,
    host: Option<&folio_core::component::ComponentHost>,
) -> bool {
    if matches!(item.body, BodyShape::None) {
        return false;
    }
    if item.detail == "built in" {
        return !matches!(item.name.as_str(), "live" | "animate");
    }
    let short = item
        .name
        .rsplit_once('.')
        .map_or(item.name.as_str(), |(_, n)| n);
    !host.into_iter().flat_map(|h| h.components()).any(|c| {
        item.detail == eco_format!("component `{}`", c.name()) && c.runtime(short).is_some()
    })
}

/// A component's insert-menu entries.
fn entries(
    component: &Registered,
    detail: &EcoString,
    names: &HashMap<(EcoString, EcoString), EcoString>,
    lang: &str,
) -> Vec<MenuEntry> {
    let namespace = component.manifest.namespace();
    let name = |element: &Name| {
        names
            .get(&(detail.clone(), element.as_str().into()))
            .cloned()
            .unwrap_or_else(|| eco_format!("{namespace}.{element}"))
    };
    let strings = &component.declarations.locale_strings;
    component
        .insert_entries()
        .iter()
        .filter_map(|entry| {
            let call = &entry.call;
            let schema = component
                .declarations
                .elements
                .iter()
                .find(|e| e.name == call.element)?;
            Some(MenuEntry {
                label: word(strings, &entry.label, lang)
                    .cloned()
                    .unwrap_or_else(|| entry.name.as_str().into()),
                detail: detail.clone(),
                entry: Some(entry.name.as_str().into()),
                element: name(&call.element),
                kind: schema.kind,
                fields: call
                    .fields
                    .iter()
                    .map(|(f, v)| (f.as_str().into(), v.clone()))
                    .collect(),
                body: call.body_markup(&name, ""),
                required: schema
                    .fields
                    .iter()
                    .filter(|f| f.default.is_none())
                    .map(|f| (f.name.as_str().into(), crate::definition::type_text(&f.ty)))
                    .collect(),
                shape: BodyShape::of(schema),
                wraps: call.body.as_ref().is_some_and(|b| b.is_empty())
                    && component.runtime(call.element.as_str()).is_none(),
                source: None,
            })
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::{
        FormItem, FormWidget, choices, closure_widget, data_file_widget, items_widget,
        one_line_expression, placeholder, takes_data, widget_of_type,
    };
    use crate::inspect::Written;

    fn closure(text: &str) -> FormWidget {
        closure_widget(Some(&Written {
            text: text.into(),
            range: 0..text.len(),
            positional: false,
        }))
    }

    fn function(params: Option<&str>, body: Option<&str>, content: bool) -> FormWidget {
        FormWidget::Function {
            params: params.map(Into::into),
            body: body.map(Into::into),
            content,
        }
    }

    #[test]
    fn closures_are_read_as_parameters_and_a_body() {
        assert_eq!(
            closure("x => height(x, u: 12, angle: 30)"),
            function(Some("x"), Some("height(x, u: 12, angle: 30)"), false)
        );
        assert_eq!(
            closure("(angle, speed) => [\n  Range: #speed\n]"),
            function(Some("angle, speed"), Some("[\n  Range: #speed\n]"), true)
        );
        assert_eq!(closure("() => 1"), function(Some(""), Some("1"), false));
        // A name, a call or two items is no closure the form can show.
        // Parameters over several lines, with a comment or destructured
        // stay with the source.
        for text in [
            "height",
            "f(x)",
            "x => x x",
            "(x => x",
            "(\n  x, // metres\n  k\n) => k * x",
            "(x /* m */) => x",
            "((x, k)) => k * x",
        ] {
            assert_eq!(closure(text), function(None, None, false), "{text}");
        }
        assert_eq!(closure_widget(None), function(None, None, false));
    }

    #[test]
    fn reader_calls_are_data_files() {
        let read = |text: &str| {
            data_file_widget(Some(&Written {
                text: text.into(),
                range: 0..text.len(),
                positional: false,
            }))
        };
        assert_eq!(
            read("csv(\"assets/a.csv\")"),
            Some(FormWidget::DataFile {
                path: Some("assets/a.csv".into()),
                reader: Some("csv".into()),
                rest: "".into(),
                other: false,
                fixed: false,
            })
        );
        assert_eq!(
            read("read(\"a.dat\", format: \"dat\")"),
            Some(FormWidget::DataFile {
                path: Some("a.dat".into()),
                reader: Some("read".into()),
                rest: ", format: \"dat\"".into(),
                other: false,
                fixed: false,
            })
        );
        // Another call, a path that is no literal, two items or a call with
        // a content block after it is none.
        for text in [
            "image(\"a.png\")",
            "csv(path)",
            "csv(\"a\") + 1",
            "(1, 2)",
            "csv(\"a\")[x]",
        ] {
            assert_eq!(read(text), None, "{text}");
        }
    }

    #[test]
    fn tuples_and_dictionaries_are_items() {
        let items = |text: &str| {
            items_widget(Some(&Written {
                text: text.into(),
                range: 0..text.len(),
                positional: false,
            }))
        };
        let item = |name: Option<&str>, text: &str| FormItem {
            name: name.map(Into::into),
            text: text.into(),
        };
        assert_eq!(
            items("(0, range-of(12, 30))"),
            Some(FormWidget::Items {
                items: vec![item(None, "0"), item(None, "range-of(12, 30)")],
                dict: false,
            })
        );
        assert_eq!(
            items("(angle: 30, speed: 12)"),
            Some(FormWidget::Items {
                items: vec![item(Some("angle"), "30"), item(Some("speed"), "12")],
                dict: true,
            })
        );
        assert_eq!(
            items("((angle: 30), (angle: 60))"),
            Some(FormWidget::Items {
                items: vec![item(None, "(angle: 30)"), item(None, "(angle: 60)")],
                dict: false,
            })
        );
        // A spread, a computed key, an empty one, content, a comment or
        // several lines are none.
        for text in [
            "(..xs, 1)",
            "(\"a\": 1)",
            "()",
            "(:)",
            "([a], 1)",
            "(1, /* m */ 2)",
            "(angle: /* launch */ 30, speed: 12)",
            "(1,\n 2)",
            "f(1, 2)",
        ] {
            assert_eq!(items(text), None, "{text}");
        }
        assert!(one_line_expression("on-step(1)"));
        assert!(one_line_expression("\"a \" + str(angle)"));
        assert!(!one_line_expression("[a]"));
        assert!(!one_line_expression("1 // m"));
        assert!(!one_line_expression("1 2"));
    }

    #[test]
    fn plain_data_fields_take_a_file() {
        for (ty, takes) in [
            ("any", true),
            ("array of number", true),
            ("dict(any)", true),
            ("str", false),
            ("function", false),
        ] {
            assert_eq!(takes_data(ty), takes, "{ty}");
        }
    }

    #[test]
    fn types_get_widgets() {
        assert_eq!(widget_of_type("bool"), FormWidget::Toggle);
        assert_eq!(
            widget_of_type(r#"choice("top", "bottom")"#),
            FormWidget::Choice(vec!["top".into(), "bottom".into()])
        );
        assert_eq!(widget_of_type("array(int)"), FormWidget::Source);
        assert_eq!(widget_of_type("function").kind(), "function");
        assert_eq!(choices("int"), None);
    }

    #[test]
    fn placeholders_fit_their_types() {
        assert_eq!(placeholder("int"), "0");
        assert_eq!(placeholder(r#"choice("a", "b")"#), "\"a\"");
        assert_eq!(placeholder("array(str)"), "()");
        assert_eq!(placeholder("ref"), "none");
    }
}
