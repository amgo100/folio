//! Element instances (SPEC §4.2, §4.3): every element, whether markup or a
//! call made it, is checked against its schema when it is made.
//!
//! A call's named arguments are fields and its positional arguments fill
//! the schema's positional fields and then the body. Each field must be
//! declared by the schema or be universal, and its value must fit the
//! field's type; required fields must be given, and the others take their
//! defaults. The body must fit the content model: inline content, blocks,
//! or the element's slots. Each problem is an error at the argument, or at
//! the call when an argument is missing.

use ecow::{EcoString, EcoVec, eco_format};
use folio_component::{
    BODY, Body, ContentKind, ElementKind, ElementSchema, FieldType, LAYOUT_HINTS, Location, Name,
    QualifiedName, Target, UNIVERSAL_FIELDS, Value as Constant,
};
use folio_syntax::{Span, is_valid_label_literal_id};

use super::content::{Content, Element, HSPACE, Node, Slot};
use super::error::{EvalError, EvalResult, StrResult, bail};
use super::ops::a_type;
use super::value::{Angle, Arg, Args, Array, Dict, Duration, Fraction, Func, Length, Value};
use super::vm::Vm;
use crate::db::{BuildMode, FileKind, data_file, missing_source, report_read};
use crate::model::{self, schema};
use crate::project::FormattingMode;
use crate::style::{STYLED, is_style_field};
use crate::variants::condition::{self, Condition};

/// The universal fields whose value may be written as a bare keyword, as a
/// stylesheet writes it: `placement: wrap`, `handout: keep`. An identifier
/// that names a variable is that variable's value.
pub(crate) const KEYWORD_FIELDS: &[&str] =
    &["placement", "side", "wrap-shape", "break-before", "handout"];

/// Fields no element has, because they are formatting (SPEC §4.2).
const FORMATTING: &[&str] = &[
    "font",
    "font-size",
    "font-weight",
    "font-style",
    "size",
    "color",
    "colour",
    "fill",
    "background",
    "weight",
    "style",
];

/// A field as a call gave it.
struct Given {
    /// The field, with its scope: `override@markscheme`.
    key: EcoString,
    /// The field without its scope.
    field: EcoString,
    /// Whether it was given by position.
    positional: bool,
    arg: Arg,
}

impl Vm<'_> {
    /// Makes an instance of an element from the arguments of a call, or
    /// from the fields markup gives it.
    pub(crate) fn instantiate(
        &mut self,
        name: &QualifiedName,
        args: Args,
        span: Span,
    ) -> EvalResult<Content> {
        let Some(schema) = schema(self.db, self.project, name) else {
            bail!(span, "unknown element `{name}`");
        };
        // A grid's data rows are cells before its body's (SPEC §7.4).
        let mut has_rows = false;
        let args = if super::grid::is_grid(name) {
            let (args, rows) = self.grid_rows(args, span)?;
            has_rows = rows;
            args
        } else if super::graphic::is_primitive(name) {
            // A primitive's geometry is spread into its fields (SPEC §9.1).
            self.graphic_args(name, args)?
        } else if is_condition(name) {
            // The variants and switches it names, in fields of their own
            // (SPEC §6.2).
            let (condition, rest) = self.variant_args(name.name.as_str(), args, span)?;
            if !rest
                .items
                .iter()
                .any(|arg| arg.name.as_deref() == Some(BODY))
            {
                // Text by position would read as one more variant.
                return Err(EvalError::new(span, eco_format!("`{name}` has no content"))
                    .with_hint(eco_format!(
                        "write it in brackets after the condition: `#{name}(\"markscheme\")[..]`"
                    ))
                    .into());
            }
            condition_args(condition, rest, span)
        } else {
            args
        };

        // Name every argument.
        // The field each positional argument binds to: a content block
        // after fields given by name fills the body (`#only(on: "2-")[..]`).
        let named: Vec<&str> = args
            .items
            .iter()
            .filter(|a| a.scope.is_none())
            .filter_map(|a| a.name.as_deref())
            .collect();
        let content: Vec<bool> = args
            .items
            .iter()
            .filter(|a| a.name.is_none())
            .map(|a| matches!(a.value, Value::Content(_)))
            .collect();
        let bound: Vec<Option<EcoString>> = schema
            .bind_positional(&named, &content)
            .into_iter()
            .map(|f| f.map(EcoString::from))
            .collect();
        let mut positional = bound.into_iter();
        let mut given: Vec<Given> = Vec::new();
        for arg in args.items {
            let (field, key, by_position) = match (&arg.name, &arg.scope) {
                (Some(field), Some(scope)) => {
                    self.check_scope(name, field, scope, arg.span)?;
                    (field.clone(), eco_format!("{field}@{scope}"), false)
                }
                (Some(field), None) => (field.clone(), field.clone(), false),
                (None, _) => match positional.next().flatten() {
                    Some(field) => (field.clone(), field, true),
                    None => return Err(unexpected_positional(name, schema, arg.span).into()),
                },
            };
            if let Some(other) = given.iter().find(|g| g.key == key) {
                if key == BODY && other.positional != by_position {
                    bail!(
                        span,
                        "duplicate field `body`: it is given by name and as the body"
                    );
                }
                bail!(arg.span, "duplicate field `{key}`");
            }
            given.push(Given {
                key,
                field,
                positional: by_position,
                arg,
            });
        }

        // Check each field.
        let mut fields = Dict::new();
        let mut label = None;
        for Given {
            key, field, arg, ..
        } in given
        {
            let arg_span = arg.span;
            let value = arg.value;
            if field == BODY {
                if let Some(value) = self.body(name, schema, value, arg_span)? {
                    match value {
                        CheckedBody::Content(content) => {
                            fields.insert(key, Value::Content(content))
                        }
                        CheckedBody::Slots(slots) => {
                            for (slot, content) in slots {
                                fields.insert(slot, Value::Content(content));
                            }
                        }
                    }
                }
            } else if UNIVERSAL_FIELDS.contains(&field.as_str()) {
                match self.universal(&field, value, arg_span)? {
                    Universal::Field(value) => fields.insert(key, value),
                    Universal::Label(id) => label = Some(id),
                }
            } else if let Some(decl) = schema.field(&field) {
                if decl.default.is_none() && value == Value::None {
                    return Err(EvalError::new(
                        arg_span,
                        eco_format!("`{name}` needs a value for `{field}`, not `none`"),
                    )
                    .into());
                }
                // Data files (D-1586-1): one path, or an array of them.
                let value = match value {
                    Value::Str(path) if decl.ty == FieldType::Files => {
                        Value::Array([Value::Str(path)].into_iter().collect())
                    }
                    other => other,
                };
                let value = coerce(&decl.ty, value, arg_span)
                    .map_err(|message| field_error(name, &field, message, arg_span))?;
                if is_builtin(name, "heading")
                    && field == "level"
                    && matches!(value, Value::Int(level) if level < 1)
                {
                    bail!(arg_span, "a heading's level is 1 or more");
                }
                if is_builtin(name, HSPACE)
                    && let Value::Length(amount) = &value
                    && amount.is_negative()
                {
                    return Err(EvalError::new(
                        arg_span,
                        eco_format!("a horizontal space cannot be negative"),
                    )
                    .with_hint("give the width of the space: `#h(18pt)`")
                    .into());
                }
                if (is_builtin(name, "image") || is_builtin(name, "icon")) && field == "path" {
                    let (path, missing) = self.image_path(name, value, arg_span)?;
                    fields.insert(key, path);
                    if missing {
                        fields.insert(MISSING.into(), Value::Bool(true));
                    }
                } else if decl.ty == FieldType::Files {
                    fields.insert(key, self.data_files(value, arg_span)?);
                } else {
                    fields.insert(key, value);
                }
            } else if is_builtin(name, "slide") || is_builtin(name, "doc") {
                // What a slide says of itself (D-1638-1), or a document
                // (D-2053-1): any named field of plain data or content,
                // which headers, footers and packages' furniture read
                // (`field(slide.eyebrow)`, `field(doc.kind)`), but one a
                // letter or two from a field it has is a typo.
                let owner = owner(name);
                let known: Vec<&str> = schema
                    .fields
                    .iter()
                    .map(|f| f.name.as_str())
                    .chain(UNIVERSAL_FIELDS.iter().copied())
                    .collect();
                if let Some(close) = typo_of(&field, &known) {
                    return Err(EvalError::new(
                        arg_span,
                        eco_format!("`{name}` has no field `{field}`"),
                    )
                    .with_hint(eco_format!(
                        "did you mean `{close}`? A {owner}'s own fields, which its furniture \
                         prints, are named apart from those it has"
                    ))
                    .into());
                }
                fields.insert(key, own_field(name, &field, value, arg_span)?);
            } else if is_builtin(name, STYLED) {
                // The fields of `styled` are style properties (SPEC §4.2,
                // §5.4, D-341-3): stored as given, and checked against
                // their properties by the style stage, as `override` is.
                fields.insert(key, value);
            } else {
                return Err(unknown_field(name, schema, &field, arg_span).into());
            }
        }

        // Required fields and defaults.
        for decl in &schema.fields {
            if fields.get(decl.name.as_str()).is_some() {
                continue;
            }
            match &decl.default {
                // One of the ways to give the condition, which is checked
                // already (`variant_args`).
                None if is_condition(name) => {}
                None => {
                    return Err(EvalError::new(
                        span,
                        eco_format!("`{name}` needs the field `{}`", decl.name),
                    )
                    .with_hint(eco_format!("give it as `{}: ..`", decl.name))
                    .into());
                }
                Some(Constant::None) => {}
                Some(default) => {
                    fields.insert(decl.name.as_str().into(), constant(default, &decl.ty, span))
                }
            }
        }

        if super::graphic::is_primitive(name) || is_builtin(name, "draw") {
            super::graphic::check(name, &fields, span, self.unbounded_geometry)?;
        }
        if is_builtin(name, "image") || is_builtin(name, "icon") {
            super::graphic::check_image_points(&fields, span)?;
        }
        let mut fields = canonical_fields(schema, fields);
        if has_rows {
            fields.insert(super::grid::HAS_ROWS.into(), Value::Bool(true));
        }
        // Content for some variants that is inline drops the blank lines a
        // body written on lines of its own starts and ends with.
        if is_either(name)
            && let Some(Value::Content(body)) = fields.get(BODY)
            && !body_holds_blocks(body)
        {
            let trimmed = trim_breaks(body);
            fields.insert(BODY.into(), Value::Content(trimmed));
        }
        // A horizontal space reads as a space where content is read as text
        // (SPEC §4.2): one that no line breaks at as a no-break space.
        if is_builtin(name, HSPACE) {
            let space = match fields.get("breakable") {
                Some(Value::Bool(false)) => Node::Text {
                    text: "\u{a0}".into(),
                    span,
                },
                _ => Node::Space(span),
            };
            fields.insert(BODY.into(), Value::Content(Content::node(space)));
        }
        let block = matches!(fields.get("block"), Some(Value::Bool(true)));
        let kind = match name.name.as_str() {
            "raw" | "math" if name.namespace.is_none() && block => ElementKind::Block,
            // A styled span is inline; content with blocks makes it a
            // styled block (SPEC §5.4).
            STYLED if name.namespace.is_none() && holds_blocks(&fields) => ElementKind::Block,
            // Content for some variants is a block where it holds blocks,
            // and inline otherwise (SPEC §6.2).
            "in-variant" | "except-variant" | "only" | "uncover" | "alert"
                if name.namespace.is_none()
                    && matches!(fields.get(BODY), Some(Value::Content(body)) if body_holds_blocks(body)) =>
            {
                ElementKind::Block
            }
            _ => schema.kind,
        };
        let element = Element {
            name: name.clone(),
            kind,
            fields,
            label,
            span,
            location: Location::DETACHED,
            origin: self.origin,
        };
        // An element a component draws gets its drawing in the Style stage
        // (SPEC §3.2, `crate::style`).
        let element = self.lowered(element)?;
        // A live region is checked as it is called, and rendered when the
        // slide around it is made (SPEC §10.6).
        self.check_live(&element)?;
        // An animation shows its final state (SPEC §10.3).
        let element = self.animated(element)?;
        let element = self.live_regions(element)?;
        Ok(Content::node(Node::Element(element)))
    }

    /// Reads what an `#in-variant` or `#except-variant` names (SPEC §6.2,
    /// D-1329-1) out of a call's arguments: the condition, checked against
    /// the project's switches, and the arguments left. Variants are given by
    /// position or as `variant:` or `variants:`, and switches by their
    /// names, `audience: "teacher"`, or in a dictionary, `switches:`.
    pub(super) fn variant_args(
        &self,
        element: &str,
        args: Args,
        span: Span,
    ) -> EvalResult<(Condition, Args)> {
        let mut condition = Condition::default();
        let mut rest = EcoVec::new();
        let texts = |value: &Value, at: Span| match condition::strings(value) {
            Some(texts) => Ok(texts),
            None => Err(EvalError::new(
                at,
                eco_format!(
                    "expected a string, or an array of strings, found {}",
                    a_type(value.type_name())
                ),
            )),
        };
        let args_span = args.span;
        for arg in args.items {
            let at = arg.span;
            let mut switches: Vec<(EcoString, Vec<EcoString>)> = Vec::new();
            match arg.name.as_deref() {
                _ if arg.scope.is_some() => rest.push(arg),
                // Content by position is the body.
                None if matches!(arg.value, Value::Content(_)) => rest.push(Arg {
                    name: Some(BODY.into()),
                    ..arg
                }),
                None | Some(condition::VARIANT | condition::VARIANTS) => {
                    condition.names.extend(texts(&arg.value, arg.span)?);
                }
                Some(name) if name == BODY || UNIVERSAL_FIELDS.contains(&name) => rest.push(arg),
                Some(condition::SWITCHES) => {
                    let Value::Dict(dict) = &arg.value else {
                        bail!(
                            arg.span,
                            "expected a dictionary of switches, found {}",
                            a_type(arg.value.type_name())
                        );
                    };
                    for (switch, value) in dict.iter() {
                        switches.push((switch.clone(), texts(value, arg.span)?));
                    }
                }
                Some(name) => switches.push((name.into(), texts(&arg.value, arg.span)?)),
            }
            for (switch, values) in switches {
                let declared = condition::declared(self.db, self.project);
                let problem = condition::undeclared(declared, &switch, None).or_else(|| {
                    values
                        .iter()
                        .find_map(|v| condition::undeclared(declared, &switch, Some(v)))
                });
                if let Some((message, hint)) = problem {
                    return Err(EvalError::new(at, message).with_hint(hint).into());
                }
                if values.is_empty() {
                    bail!(at, "the switch `{switch}` is given no value");
                }
                if condition.switches.iter().any(|(other, _)| *other == switch) {
                    bail!(at, "duplicate switch `{switch}`");
                }
                condition.switches.push((switch, values));
            }
        }
        if condition.names.is_empty() && condition.switches.is_empty() {
            return Err(EvalError::new(
                span,
                eco_format!("`{element}` needs a variant or a switch"),
            )
            .with_hint(eco_format!(
                "name a variant, `#{element}(\"markscheme\")[..]`, or a switch the manifest \
                 declares, `#{element}(audience: \"teacher\")[..]`"
            ))
            .into());
        }
        if !condition.names.is_empty() && !condition.switches.is_empty() {
            return Err(EvalError::new(
                span,
                eco_format!("`{element}` takes variants or switches, not both"),
            )
            .with_hint(
                "name variants to show it in any of them, or switches to show it where all of \
                 them match; one inside the other asks for both",
            )
            .into());
        }
        Ok((condition, Args::new(args_span, rest)))
    }

    /// Makes a slot's sub-block: `#statement[..]` in `#example[..]`.
    pub(crate) fn slot(
        &mut self,
        parent: &QualifiedName,
        slot: &Name,
        mut args: Args,
        span: Span,
    ) -> EvalResult<Value> {
        let body = match args.eat() {
            Some(Arg {
                name: None, value, ..
            }) => value,
            Some(arg) => bail!(arg.span, "a slot takes only its content"),
            None => Value::Content(Content::new()),
        };
        if let Some(arg) = args.eat() {
            bail!(arg.span, "a slot takes only its content");
        }
        let body = match body {
            Value::Content(content) => content,
            Value::Str(text) => Content::node(Node::Text { text, span }),
            Value::None => Content::new(),
            other => bail!(
                span,
                "expected content for slot `{slot}`, found {}",
                a_type(other.type_name())
            ),
        };
        Ok(Value::Content(Content::node(Node::Slot(Slot {
            parent: parent.clone(),
            name: slot.clone(),
            body,
            span,
        }))))
    }

    /// Checks that a field may be limited to a variant or target, and that
    /// the scope names one.
    fn check_scope(
        &self,
        element: &QualifiedName,
        field: &str,
        scope: &str,
        span: Span,
    ) -> EvalResult<()> {
        // No property of `styled` can, its hints and its `override` alike
        // (SPEC §5.4); its other universal fields are refused below, as on
        // any element.
        if is_builtin(element, STYLED) && (field == "override" || is_style_field(field)) {
            return Err(EvalError::new(
                span,
                eco_format!("a property of `styled` cannot be limited to a variant or target"),
            )
            .with_hint("use a scoped rule instead: `#rule @variant markscheme strong { .. }`")
            .into());
        }
        if field != "override" && !LAYOUT_HINTS.contains(&field) {
            return Err(EvalError::new(
                span,
                eco_format!("field `{field}` of `{element}` cannot be limited to a variant or target"),
            )
            .with_hint("only `override` and layout hints can; content that differs by variant belongs in `#if variant == ..`")
            .into());
        }
        let manifest = self.project.manifest(self.db);
        let is_variant = manifest.variants.iter().any(|v| v.name.v.as_str() == scope);
        let is_target = Target::ALL.iter().any(|t| t.as_str() == scope);
        if !is_variant && !is_target {
            let mut names: Vec<String> = manifest
                .variants
                .iter()
                .map(|v| format!("`{}`", v.name.v))
                .collect();
            names.extend(Target::ALL.iter().map(|t| format!("`{}`", t.as_str())));
            return Err(EvalError::new(
                span,
                eco_format!("`{scope}` is neither a variant nor a target"),
            )
            .with_hint(eco_format!(
                "a field can be limited to {}",
                names.join(", ")
            ))
            .into());
        }
        Ok(())
    }

    /// Checks a body against the element's content model.
    fn body(
        &self,
        name: &QualifiedName,
        schema: &ElementSchema,
        value: Value,
        span: Span,
    ) -> EvalResult<Option<CheckedBody>> {
        let content = match value {
            Value::None => return Ok(None),
            Value::Content(content) => content,
            Value::Str(text) => Content::node(Node::Text { text, span }),
            other => bail!(
                span,
                "expected content for the body of `{name}`, found {}",
                a_type(other.type_name())
            ),
        };
        match &schema.body {
            Body::None => Err(EvalError::new(span, eco_format!("`{name}` takes no body"))
                .with_hint(match schema.fields.first() {
                    Some(field) => {
                        eco_format!("its fields are given by name: `{}: ..`", field.name)
                    }
                    None => "remove the content block".into(),
                })
                .into()),
            Body::Content(kind) => {
                check_slots(&content)?;
                // `styled`, `#in-variant` and `#except-variant` hold blocks
                // too.
                let either = is_builtin(name, STYLED) || is_either(name);
                if *kind == ContentKind::Inline && !either {
                    check_inline(&content, || eco_format!("the body of `{name}`"), span)?;
                }
                Ok(Some(CheckedBody::Content(content)))
            }
            Body::Slots(slots) => {
                let mut filled: Vec<(EcoString, Content)> = Vec::new();
                for node in content.nodes() {
                    match node {
                        Node::Space(_) | Node::Parbreak(_) => {}
                        Node::Slot(slot) if &slot.parent == name => {
                            let decl = slots
                                .iter()
                                .find(|s| s.name == slot.name)
                                .expect("slots are defined from the schema");
                            if filled.iter().any(|(n, _)| n.as_str() == slot.name.as_str()) {
                                bail!(
                                    slot.span,
                                    "slot `{}` of `{name}` is filled twice",
                                    slot.name
                                );
                            }
                            check_slots(&slot.body)?;
                            if decl.content == ContentKind::Inline {
                                check_inline(
                                    &slot.body,
                                    || eco_format!("slot `{}` of `{name}`", slot.name),
                                    slot.span,
                                )?;
                            }
                            filled.push((slot.name.as_str().into(), slot.body.clone()));
                        }
                        Node::Slot(slot) => return Err(misplaced_slot(slot).into()),
                        other => {
                            let names: Vec<String> =
                                slots.iter().map(|s| format!("`#{}[..]`", s.name)).collect();
                            return Err(EvalError::new(
                                other.span().unwrap_or(span),
                                eco_format!("the body of `{name}` holds only its slots"),
                            )
                            .with_hint(eco_format!("put this content in {}", names.join(" or ")))
                            .into());
                        }
                    }
                }
                Ok(Some(CheckedBody::Slots(filled)))
            }
        }
    }

    /// Checks a universal field (SPEC §4.2, §5.4).
    fn universal(&self, field: &str, value: Value, span: Span) -> EvalResult<Universal> {
        let error = |message: &str| -> EvalResult<Universal> {
            Err(EvalError::new(span, eco_format!("`{field}` {message}")).into())
        };
        Ok(Universal::Field(match (field, value) {
            ("class", Value::Str(text)) => {
                let names: Array = text
                    .split_whitespace()
                    .map(|n| Value::Str(n.into()))
                    .collect();
                check_classes(&names, span)?;
                Value::Array(names)
            }
            ("class", Value::Array(names)) => {
                check_classes(&names, span)?;
                Value::Array(names)
            }
            ("class", _) => return error("takes class names, such as `\"hard\"`"),
            ("id", Value::Str(id) | Value::Label(id)) => {
                if !is_valid_label_literal_id(&id) {
                    return Err(EvalError::new(span, eco_format!("`{id}` is not a valid label"))
                        .with_hint("a label has letters, digits, `-`, `_` and `:`, and does not end with `:` or `-`")
                        .into());
                }
                return Ok(Universal::Label(id));
            }
            ("id", _) => return error("takes a label, such as `<fig:ball>`"),
            ("steps", Value::Int(step)) if step >= 1 => Value::Str(eco_format!("{step}")),
            ("steps", Value::Str(steps)) => {
                check_steps(&steps).map_err(|m| EvalError::new(span, m))?;
                Value::Str(steps)
            }
            ("steps", _) => return error("takes steps such as `\"2-\"` or `\"1,3-4\"`"),
            ("handout", Value::Str(word)) if word == "keep" => Value::Str(word),
            ("handout", _) => return error("takes `keep`"),
            ("override", Value::Dict(dict)) => Value::Dict(dict),
            ("override", _) => {
                return error("takes a dictionary of properties, such as `(space-before: 24pt)`");
            }
            // Layout hints are stored; the style stage checks them against
            // their properties.
            (_, value) => value,
        }))
    }

    /// Resolves the paths of a field of data files, such as a
    /// bibliography's, against the file the call is written in, and checks
    /// that each exists (D-1586-1).
    fn data_files(&self, value: Value, span: Span) -> EvalResult<Value> {
        let Value::Array(items) = value else {
            return Ok(value);
        };
        let mut out = Array::new();
        for item in items.iter() {
            let Value::Str(text) = item else {
                continue;
            };
            let Some(path) = self.file.join(text) else {
                return Err(EvalError::new(
                    span,
                    eco_format!("`{text}` is not a path in the project"),
                )
                .with_hint("Folio reads files only inside the project directory")
                .into());
            };
            report_read(self.db, path.clone(), FileKind::Data);
            if data_file(self.db, self.project, path.clone()).is_none() {
                bail!(span, "file `{}` not found", path.as_str());
            }
            out.push(Value::Str(path.as_str().into()));
        }
        Ok(Value::Array(out))
    }

    /// Resolves an image's path against the file it is written in, and
    /// checks that the file exists. The second value says whether it does
    /// not and a placeholder stands for the image (SPEC §7.2, D-1341-1),
    /// which an `image` has in a build that need not be complete, with a
    /// warning; elsewhere a missing file is an error.
    fn image_path(
        &mut self,
        element: &QualifiedName,
        value: Value,
        span: Span,
    ) -> EvalResult<(Value, bool)> {
        let Value::Str(text) = value else {
            return Ok((value, false));
        };
        let Some(path) = self.file.join(&text) else {
            return Err(
                EvalError::new(span, eco_format!("`{text}` is not a path in the project"))
                    .with_hint("Folio reads files only inside the project directory")
                    .into(),
            );
        };
        report_read(self.db, path.clone(), FileKind::Image);
        if data_file(self.db, self.project, path.clone()).is_none() {
            // A file the host found but could not take, an output among
            // them: say why.
            if self.project.unreadable(self.db).contains_key(&path) {
                let (message, hint) = missing_source(self.db, self.project, &path);
                let mut error = EvalError::new(span, message);
                if let Some(hint) = hint {
                    error = error.with_hint(hint);
                }
                return Err(error.into());
            }
            let message = eco_format!("file `{}` not found", path.as_str());
            // A build that has to be complete, and an icon, which has no
            // room for words, have no placeholder.
            let complete = match *self.project.mode(self.db) {
                BuildMode::Ci => true,
                BuildMode::Build => {
                    self.project.manifest(self.db).formatting.mode.v == FormattingMode::Strict
                }
                // The preview shows the draft, as it does with system
                // fonts; `folio watch` writes no file with a box in it.
                BuildMode::Watch => false,
            };
            if complete || !is_builtin(element, "image") {
                return Err(EvalError::new(span, message)
                    .with_code(MISSING_IMAGE)
                    .into());
            }
            self.warn(
                EvalError::warning(span, message)
                    .with_code(MISSING_IMAGE)
                    .with_hint(
                        "until the file exists, a box with the image's `alt` text stands in its \
                         place; `--ci` and `--strict` make this an error",
                    ),
            );
            return Ok((Value::Str(path.as_str().into()), true));
        }
        Ok((Value::Str(path.as_str().into()), false))
    }
}

/// The field evaluation gives an `image` whose file does not exist, where
/// a placeholder stands for it (SPEC §7.2, #1341): `true`.
pub const MISSING: &str = "missing";

/// The field evaluation gives the `image` that stands for a camera's live
/// picture (SPEC §13.10): `true`.
pub const CAMERA: &str = "camera";

/// The code of the diagnostic for an image whose file does not exist
/// (`docs/diagnostics-json.md`).
pub const MISSING_IMAGE: &str = "missing-image";

/// Whether an element is content for some variants: `#in-variant` or
/// `#except-variant` (SPEC §6.2).
fn is_condition(name: &QualifiedName) -> bool {
    is_builtin(name, "in-variant") || is_builtin(name, "except-variant")
}

/// The arguments that give an `#in-variant` or `#except-variant` its
/// condition as fields: one variant as `variant`, several as `variants`, and
/// switches as `switches`, a dictionary, each with its value, or an array of
/// several.
fn condition_args(condition: Condition, mut args: Args, span: Span) -> Args {
    let text = |texts: Vec<EcoString>| -> Value {
        match <[EcoString; 1]>::try_from(texts) {
            Ok([text]) => Value::Str(text),
            Err(texts) => Value::Array(texts.into_iter().map(Value::Str).collect()),
        }
    };
    let (name, value) = if condition.switches.is_empty() {
        let name = match condition.names.len() {
            1 => condition::VARIANT,
            _ => condition::VARIANTS,
        };
        (name, text(condition.names))
    } else {
        let switches = condition.switches.into_iter();
        let dict = switches.map(|(switch, values)| (switch, text(values)));
        (condition::SWITCHES, Value::Dict(dict.collect()))
    };
    args.items.push(Arg {
        span,
        name: Some(name.into()),
        scope: None,
        value,
        spelling: None,
    });
    args
}

/// The fields of an instance in their canonical order (SPEC §4.3), so that
/// the order of a call's arguments changes neither the instance nor what is
/// made from it. The order is the schema's: the positional fields, with the
/// body where they place it; the other declared fields, in declaration
/// order; the body, if the positional fields do not place it; and the
/// universal fields, in the order of [`UNIVERSAL_FIELDS`], each followed by
/// its versions limited to a variant or target, by scope. A body of slots
/// stands as its slots, in declaration order.
///
/// It ranks the fields the instance has, rather than looking up every
/// field the schema could have (#622), and returns `fields` as it is when
/// they are in order already.
pub(crate) fn canonical_fields(schema: &ElementSchema, fields: Dict) -> Dict {
    let body: Vec<&str> = match &schema.body {
        Body::Slots(slots) => slots.iter().map(|slot| slot.name.as_str()).collect(),
        Body::None | Body::Content(_) => vec![BODY],
    };
    let mut order: Vec<&str> = Vec::with_capacity(
        schema.positional.len() + schema.fields.len() + 2 * body.len() + UNIVERSAL_FIELDS.len(),
    );
    for name in &schema.positional {
        match name.as_str() {
            BODY => order.extend(&body),
            field => order.push(field),
        }
    }
    order.extend(schema.fields.iter().map(|decl| decl.name.as_str()));
    order.extend(&body);
    let universal = order.len();
    order.extend(UNIVERSAL_FIELDS);

    // Each field's place: its first in `order`; a universal field's version
    // limited to a variant or target (`field@scope`, which only `override`
    // and the layout hints have) right after the field, by scope; any other
    // key after them all, in the order it came in.
    let ranks: Vec<(usize, Option<&str>)> = fields
        .iter()
        .map(|(key, _)| {
            if let Some(at) = order.iter().position(|name| *name == key.as_str()) {
                return (at, None);
            }
            let scoped = key.split_once('@').and_then(|(field, _)| {
                UNIVERSAL_FIELDS
                    .iter()
                    .position(|u| *u == field)
                    .map(|rank| (universal + rank, Some(key.as_str())))
            });
            scoped.unwrap_or((usize::MAX, None))
        })
        .collect();
    if ranks.is_sorted() {
        return fields;
    }
    let mut sorted: Vec<usize> = (0..ranks.len()).collect();
    // Stable, so that keys of equal rank keep the order they came in.
    sorted.sort_by_key(|&i| ranks[i]);
    let pairs: Vec<(&EcoString, &Value)> = fields.iter().collect();
    let mut out = Dict::new();
    for i in sorted {
        let (key, value) = pairs[i];
        out.insert(key.clone(), value.clone());
    }
    out
}

/// A checked body: content, or the content of each slot.
enum CheckedBody {
    Content(Content),
    Slots(Vec<(EcoString, Content)>),
}

/// A checked universal field: a value to store, or the element's label.
enum Universal {
    Field(Value),
    Label(EcoString),
}

/// Converts a value to a field's type: strings become text in content
/// fields, and content fields must be inline.
pub(super) fn coerce(ty: &FieldType, value: Value, span: Span) -> StrResult<Value> {
    let found = || {
        eco_format!(
            "expected {}, found {}",
            describe(ty),
            a_type(value.type_name())
        )
    };
    Ok(match (ty, &value) {
        (_, Value::None) => value,
        (FieldType::Content, Value::Content(content)) => {
            check_inline_str(content)?;
            check_no_slots(content)?;
            value
        }
        (FieldType::Content, Value::Str(text)) => Value::Content(Content::node(Node::Text {
            text: text.clone(),
            span,
        })),
        (FieldType::Str, Value::Str(_))
        | (FieldType::Int, Value::Int(_))
        | (FieldType::Number, Value::Int(_) | Value::Float(_))
        | (FieldType::Bool, Value::Bool(_))
        | (FieldType::Ref, Value::Label(_))
        | (FieldType::Length, Value::Length(_))
        | (FieldType::Color, Value::Color(_)) => value,
        (FieldType::Choice(options), Value::Str(text)) => {
            if !options.contains(text) {
                let list: Vec<String> = options.iter().map(|o| format!("{o:?}")).collect();
                return Err(eco_format!(
                    "expected one of {}, found {text:?}",
                    list.join(", ")
                ));
            }
            value
        }
        // An element named by its bare name is stored as its qualified
        // name, which the stages that read the field look elements up by.
        (FieldType::Element, Value::Func(Func::Element(name))) => {
            Value::Str(name.to_string().into())
        }
        (FieldType::Element, Value::Str(text)) => {
            return Err(eco_format!(
                "expected an element, found a string; write the element's name without quotes: \
                 `{text}`"
            ));
        }
        (FieldType::Ref, Value::Str(text)) => {
            return Err(eco_format!("a reference is a label; write `<{text}>`"));
        }
        // A function, which a graphic generator samples (SPEC §3.2).
        (FieldType::Function, Value::Func(_)) => value,
        (FieldType::Duration, Value::Duration(_)) => value,
        (FieldType::Start, Value::Dict(dict)) if dict.get(super::runtime::TRIGGER).is_some() => {
            value
        }
        (FieldType::Published, Value::Dict(dict))
            if super::runtime::published_parts(dict).is_some() =>
        {
            value
        }
        // Any plain value, which the element's component checks.
        (FieldType::Any, v) if super::generate::is_plain(v) => value,
        // A component has no font size to read it at.
        (FieldType::Any, Value::Length(_)) => {
            return Err(
                "a length here depends on no font size; write it in `pt`, `mm` or `cm`".into(),
            );
        }
        // Paths of data files, which the call resolves.
        (FieldType::Files, Value::Array(items)) => {
            if let Some(i) = items.iter().position(|v| !matches!(v, Value::Str(_))) {
                return Err(eco_format!(
                    "item {i}: expected a path, found {}",
                    items.as_slice()[i].type_name()
                ));
            }
            value
        }
        (FieldType::Array(item), Value::Array(items)) => {
            let mut out = Array::with_capacity(items.len());
            for (i, v) in items.iter().enumerate() {
                out.push(coerce(item, v.clone(), span).map_err(|m| eco_format!("item {i}: {m}"))?);
            }
            Value::Array(out)
        }
        (FieldType::Dict(item), Value::Dict(dict)) => {
            let mut out = Dict::new();
            for (k, v) in dict.iter() {
                out.insert(
                    k.clone(),
                    coerce(item, v.clone(), span).map_err(|m| eco_format!("key {k:?}: {m}"))?,
                );
            }
            Value::Dict(out)
        }
        _ => return Err(found()),
    })
}

/// A field type as an error message names it.
fn describe(ty: &FieldType) -> EcoString {
    match ty {
        FieldType::Content => "content".into(),
        FieldType::Str => "a string".into(),
        FieldType::Int => "an integer".into(),
        FieldType::Number => "a number".into(),
        FieldType::Bool => "a boolean".into(),
        FieldType::Choice(_) => "a string".into(),
        FieldType::Ref => "a label".into(),
        FieldType::Array(item) => eco_format!("an array of {}", plural(item)),
        FieldType::Dict(item) => eco_format!("a dictionary of {}", plural(item)),
        FieldType::Length => "a length".into(),
        FieldType::Color => "a colour".into(),
        FieldType::Element => "an element".into(),
        FieldType::Function => "a function".into(),
        FieldType::Duration => "a duration".into(),
        FieldType::Start => {
            "a start condition (`on-step(n)`, `on-click`, `on(<label>)` or `manual`)".into()
        }
        FieldType::Published => "a published value (`<score>.points`)".into(),
        FieldType::Any => "a value".into(),
        FieldType::Files => "a path or an array of paths".into(),
    }
}

fn plural(ty: &FieldType) -> EcoString {
    match ty {
        FieldType::Content => "content".into(),
        FieldType::Str | FieldType::Choice(_) => "strings".into(),
        FieldType::Int => "integers".into(),
        FieldType::Number => "numbers".into(),
        FieldType::Bool => "booleans".into(),
        FieldType::Ref => "labels".into(),
        FieldType::Array(_) => "arrays".into(),
        FieldType::Dict(_) => "dictionaries".into(),
        FieldType::Length => "lengths".into(),
        FieldType::Color => "colours".into(),
        FieldType::Element => "elements".into(),
        FieldType::Function => "functions".into(),
        FieldType::Duration => "durations".into(),
        FieldType::Start => "start conditions".into(),
        FieldType::Published => "published values".into(),
        FieldType::Any => "values".into(),
        FieldType::Files => "paths".into(),
    }
}

/// A default value as the evaluator represents it. A string default of a
/// content field is its text.
fn constant(value: &Constant, ty: &FieldType, span: Span) -> Value {
    let item = match ty {
        FieldType::Array(item) | FieldType::Dict(item) => item.as_ref(),
        _ => ty,
    };
    match value {
        Constant::None => Value::None,
        Constant::Auto => Value::Auto,
        Constant::Bool(v) => Value::Bool(*v),
        Constant::Int(v) => Value::Int(*v),
        Constant::Number(v) => Value::Float(*v),
        Constant::Str(text) if *ty == FieldType::Content => {
            Value::Content(Content::node(Node::Text {
                text: text.clone(),
                span,
            }))
        }
        Constant::Str(text) => Value::Str(text.clone()),
        Constant::Keyword(word) => Value::Str(word.as_str().into()),
        Constant::Length(abs) => Value::Length(Length::abs(*abs)),
        Constant::Em(em) => Value::Length(Length::em(*em)),
        Constant::Ratio(ratio) => Value::Ratio(*ratio),
        Constant::Color(color) => Value::Color(*color),
        Constant::Duration(seconds) => Value::Duration(Duration(*seconds)),
        Constant::Angle(radians) => Value::Angle(Angle(*radians)),
        Constant::Fraction(fr) => Value::Fraction(Fraction(*fr)),
        // No field type accepts a call, so the registry rejects it as a
        // default.
        Constant::Call(..) => Value::None,
        Constant::Array(items) => {
            Value::Array(items.iter().map(|v| constant(v, item, span)).collect())
        }
        Constant::Dict(pairs) => {
            let mut dict = Dict::new();
            for (key, value) in pairs {
                dict.insert(key.as_str().into(), constant(value, item, span));
            }
            Value::Dict(dict)
        }
    }
}

/// Whether a name is the built-in element `builtin`.
fn is_builtin(name: &QualifiedName, builtin: &str) -> bool {
    name.namespace.is_none() && name.name.as_str() == builtin
}

/// Whether the body among an instance's fields holds blocks: a paragraph
/// break or a block element.
fn holds_blocks(fields: &Dict) -> bool {
    let Some(Value::Content(body)) = fields.get(BODY) else {
        return false;
    };
    body.nodes().iter().any(|node| match node {
        Node::Parbreak(_) => true,
        Node::Element(element) => model::is_block(element.kind),
        _ => false,
    })
}

/// Whether content holds blocks: a block element (a float too), or a
/// paragraph break between two pieces of content. Breaks at its start or
/// end, as a body written on lines of its own has, do not count.
pub(super) fn body_holds_blocks(content: &Content) -> bool {
    let nodes = content.nodes();
    let filled = |node: &Node| !matches!(node, Node::Space(_) | Node::Parbreak(_));
    let (Some(first), Some(last)) = (
        nodes.iter().position(filled),
        nodes.iter().rposition(filled),
    ) else {
        return false;
    };
    nodes[first..=last].iter().any(|node| match node {
        Node::Parbreak(_) => true,
        Node::Element(element) => model::is_block(element.kind),
        _ => false,
    })
}

/// Content without the blank lines it starts or ends with: a run of
/// spaces and paragraph breaks at either end that holds a break goes; any
/// other space there stays.
pub(super) fn trim_breaks(content: &Content) -> Content {
    let nodes = content.nodes();
    let blank = |node: &Node| matches!(node, Node::Space(_) | Node::Parbreak(_));
    let lead = nodes.iter().take_while(|n| blank(n)).count();
    let trail = nodes.iter().rev().take_while(|n| blank(n)).count();
    let breaks = |run: &[Node]| run.iter().any(|n| matches!(n, Node::Parbreak(_)));
    let start = if breaks(&nodes[..lead]) { lead } else { 0 };
    let end = if breaks(&nodes[nodes.len() - trail..]) {
        nodes.len() - trail
    } else {
        nodes.len()
    };
    if start == 0 && end == nodes.len() {
        return content.clone();
    }
    if start >= end {
        return Content::new();
    }
    nodes[start..end].iter().cloned().collect()
}

/// Checks that content is inline: no paragraph breaks, and no blocks.
fn check_inline(content: &Content, what: impl Fn() -> EcoString, span: Span) -> EvalResult<()> {
    for node in content.nodes() {
        match node {
            Node::Parbreak(_) => bail!(
                span,
                "{} takes inline content, but has a paragraph break",
                what()
            ),
            Node::Element(element) if model::is_block(element.kind) => {
                return Err(EvalError::new(
                    element.span,
                    eco_format!(
                        "{} takes inline content, but `{}` is a block",
                        what(),
                        element.name
                    ),
                )
                .into());
            }
            _ => {}
        }
    }
    Ok(())
}

/// [`check_inline`] for a content field, whose caller adds the span.
fn check_inline_str(content: &Content) -> StrResult<()> {
    for node in content.nodes() {
        match node {
            Node::Parbreak(_) => {
                return Err("expected inline content, found a paragraph break".into());
            }
            Node::Element(element) if model::is_block(element.kind) => {
                return Err(eco_format!(
                    "expected inline content, found `{}`, which is a block",
                    element.name
                ));
            }
            _ => {}
        }
    }
    Ok(())
}

/// Checks that content holds no slot's sub-block, which belongs directly
/// in the body of its element.
pub(crate) fn check_slots(content: &Content) -> EvalResult<()> {
    for node in content.nodes() {
        if let Node::Slot(slot) = node {
            return Err(misplaced_slot(slot).into());
        }
    }
    Ok(())
}

fn check_no_slots(content: &Content) -> StrResult<()> {
    for node in content.nodes() {
        if let Node::Slot(slot) = node {
            return Err(eco_format!(
                "`#{}` fills a slot of `{}`, so it belongs directly in its body",
                slot.name,
                slot.parent
            ));
        }
    }
    Ok(())
}

pub(crate) fn misplaced_slot(slot: &Slot) -> EvalError {
    EvalError::new(
        slot.span,
        eco_format!(
            "`#{}` fills a slot of `{}`, so it belongs directly in its body",
            slot.name,
            slot.parent
        ),
    )
}

fn check_classes(names: &[Value], span: Span) -> EvalResult<()> {
    if names.is_empty() {
        bail!(span, "`class` needs at least one class name");
    }
    for name in names {
        match name {
            Value::Str(text) if folio_component::is_ident(text) => {}
            Value::Str(text) => bail!(span, "`{text}` is not a class name"),
            other => bail!(
                span,
                "expected a class name, found {}",
                a_type(other.type_name())
            ),
        }
    }
    Ok(())
}

/// Whether an element is inline where its body is inline and a block where
/// its body holds blocks: content for some variants (SPEC §6.2) and the
/// step controls `only`, `uncover` and `alert` (§10.1).
fn is_either(name: &QualifiedName) -> bool {
    name.namespace.is_none()
        && matches!(
            name.name.as_str(),
            "in-variant" | "except-variant" | "only" | "uncover" | "alert"
        )
}

/// Checks a step specification (SPEC §10.1): comma-separated items, each a
/// step (`3`, `+`, `.`), a range (`2-4`), or an open range (`2-`, `-3`).
fn check_steps(steps: &str) -> StrResult<()> {
    let number =
        |s: &str| s.bytes().all(|b| b.is_ascii_digit()) && s.parse::<u32>().is_ok_and(|n| n >= 1);
    let step = |s: &str| s == "+" || s == "." || number(s);
    let item = |item: &str| match item.split_once('-') {
        None => step(item),
        Some(("", "")) => false,
        Some((from, to)) => {
            (from.is_empty() || step(from))
                && (to.is_empty() || step(to))
                && match (from.parse::<u32>(), to.parse::<u32>()) {
                    (Ok(from), Ok(to)) => from <= to,
                    _ => true,
                }
        }
    };
    if !steps.trim().is_empty() && steps.split(',').map(str::trim).all(item) {
        Ok(())
    } else {
        Err(eco_format!(
            "`{steps}` is not a step specification; write steps such as `\"3\"`, `\"2-4\"`, \
             `\"2-\"` or `\"1,3-4\"`"
        ))
    }
}

/// The name among `known` that `word` is a typo of: one letter wrong,
/// missing, added or two swapped in a word of five letters or more, so
/// that short fields of a slide's or a document's own (`mode`) are not
/// taken for others.
fn typo_of<'k>(word: &str, known: &[&'k str]) -> Option<&'k str> {
    let a: Vec<char> = word.chars().collect();
    if a.len() < 5 {
        return None;
    }
    known.iter().copied().find(|candidate| {
        let b: Vec<char> = candidate.chars().collect();
        if a == b {
            return false;
        }
        match a.len().abs_diff(b.len()) {
            0 => {
                let diff: Vec<usize> = (0..a.len()).filter(|&i| a[i] != b[i]).collect();
                diff.len() == 1
                    || (diff.len() == 2
                        && diff[1] == diff[0] + 1
                        && a[diff[0]] == b[diff[1]]
                        && a[diff[1]] == b[diff[0]])
            }
            1 => {
                let (long, short) = if a.len() > b.len() {
                    (&a, &b)
                } else {
                    (&b, &a)
                };
                (0..long.len()).any(|skip| {
                    long.iter()
                        .enumerate()
                        .filter(|&(i, _)| i != skip)
                        .map(|(_, c)| c)
                        .eq(short.iter())
                })
            }
            _ => false,
        }
    })
}

/// What `#slide` and `#doc` make, as messages about the named fields each
/// says of itself call it.
fn owner(element: &QualifiedName) -> &'static str {
    match element.name.as_str() {
        "doc" => "document",
        _ => "slide",
    }
}

/// A named field that a `#slide` (D-1638-1) or the `#doc` call (D-2053-1)
/// says of itself: content, text, a number, a boolean, or an array of
/// them; anything else is an error.
fn own_field(
    element: &QualifiedName,
    field: &str,
    value: Value,
    span: Span,
) -> Result<Value, EvalError> {
    fn plain(value: &Value) -> bool {
        matches!(
            value,
            Value::None
                | Value::Content(_)
                | Value::Str(_)
                | Value::Int(_)
                | Value::Float(_)
                | Value::Bool(_)
        )
    }
    let fits = match &value {
        Value::Array(items) => items.iter().all(plain),
        other => plain(other),
    };
    // Content is text alone: furniture prints it as text in every variant,
    // so nothing in it may be shown in one variant and hidden in another,
    // as an answer, a variant's content or an element a variant's rule
    // hides would be (SPEC §6.4).
    let contents = match &value {
        Value::Array(items) => items.iter().collect::<Vec<_>>(),
        other => vec![other],
    };
    for item in contents {
        if let Value::Content(content) = item
            && let Some(name) = not_text(content)
        {
            return Err(field_error(
                element,
                field,
                eco_format!(
                    "a {}'s field holds text, not {name}: furniture prints it in every \
                     variant, so it cannot hide a part of it",
                    owner(element)
                ),
                span,
            ));
        }
    }
    if fits {
        Ok(value)
    } else {
        Err(field_error(
            element,
            field,
            eco_format!(
                "a {}'s field holds content, text, a number, a boolean or an array of \
                 them, not {}",
                owner(element),
                a_type(value.type_name())
            ),
            span,
        ))
    }
}

/// The first thing in `content` that is not text or a number or date a
/// script shows: an element by its name, or a paragraph break, a slot or a
/// scoped rule.
fn not_text(content: &Content) -> Option<EcoString> {
    content.nodes().iter().find_map(|node| match node {
        Node::Text { .. } | Node::Space(_) | Node::Linebreak(_) | Node::Quote { .. } => None,
        Node::Element(element) if super::content::is_script_value(element) => None,
        Node::Element(element) => Some(eco_format!("`{}`", element.name)),
        Node::Parbreak(_) => Some("a paragraph break".into()),
        Node::Slot(slot) => Some(eco_format!("the slot `{}`", slot.name)),
        Node::Rule(_) => Some("a scoped rule".into()),
    })
}

fn field_error(element: &QualifiedName, field: &str, message: EcoString, span: Span) -> EvalError {
    EvalError::new(
        span,
        eco_format!("field `{field}` of `{element}`: {message}"),
    )
}

fn unknown_field(
    element: &QualifiedName,
    schema: &ElementSchema,
    field: &str,
    span: Span,
) -> EvalError {
    let mut error = EvalError::new(span, eco_format!("`{element}` has no field `{field}`"));
    if FORMATTING.contains(&field) {
        error = error.with_hint(
            "formatting belongs in a stylesheet; give the element a `class`, or use `override` for this one instance",
        );
    } else if schema.slot(field).is_some() {
        error = error.with_hint(eco_format!(
            "`{field}` is a slot: fill it with `#{field}[..]` in the body"
        ));
    } else if !schema.fields.is_empty() {
        let names: Vec<String> = schema
            .fields
            .iter()
            .map(|f| format!("`{}`", f.name))
            .collect();
        error = error.with_hint(eco_format!("its fields are {}", names.join(", ")));
    }
    error
}

fn unexpected_positional(element: &QualifiedName, schema: &ElementSchema, span: Span) -> EvalError {
    let error = EvalError::new(span, "unexpected argument");
    match schema.positional_order().count() {
        0 => error.with_hint(eco_format!("`{element}` takes its fields by name")),
        _ => error.with_hint(eco_format!(
            "`{element}` takes {} by position; give other fields by name",
            schema
                .positional_order()
                .map(|f| format!("`{f}`"))
                .collect::<Vec<_>>()
                .join(" and ")
        )),
    }
}

#[cfg(test)]
mod canonical_tests {
    use super::*;
    use crate::model::builtins;

    /// The canonical order as it was computed before #622: every field the
    /// schema could have, removed from the instance's in turn.
    fn by_removal(schema: &ElementSchema, mut fields: Dict) -> Dict {
        let body: Vec<&str> = match &schema.body {
            Body::Slots(slots) => slots.iter().map(|slot| slot.name.as_str()).collect(),
            Body::None | Body::Content(_) => vec![BODY],
        };
        let mut order: Vec<EcoString> = Vec::new();
        for name in &schema.positional {
            match name.as_str() {
                BODY => order.extend(body.iter().map(|&key| key.into())),
                field => order.push(field.into()),
            }
        }
        order.extend(schema.fields.iter().map(|decl| decl.name.as_str().into()));
        order.extend(body.iter().map(|&key| key.into()));
        let mut scoped: Vec<(usize, EcoString)> = fields
            .iter()
            .filter_map(|(key, _)| {
                let (field, _) = key.split_once('@')?;
                let rank = UNIVERSAL_FIELDS.iter().position(|u| *u == field)?;
                Some((rank, key.clone()))
            })
            .collect();
        scoped.sort();
        let mut scoped = scoped.into_iter().peekable();
        for (rank, universal) in UNIVERSAL_FIELDS.iter().enumerate() {
            order.push((*universal).into());
            while let Some((_, key)) = scoped.next_if(|(r, _)| *r == rank) {
                order.push(key);
            }
        }
        let mut out = Dict::new();
        for key in order {
            if let Some(value) = fields.remove(&key) {
                out.insert(key, value);
            }
        }
        for (key, value) in fields.iter() {
            out.insert(key.clone(), value.clone());
        }
        out
    }

    /// Ranking the fields an instance has gives the order that removing
    /// every field the schema could have gave, for every built-in schema,
    /// with scoped universal fields and keys no schema names, in shuffled
    /// orders; and the same order of keys (#622).
    #[test]
    fn ranking_matches_removal() {
        let extra = [
            "override@exam",
            "class",
            "zzz",
            "width@pdf",
            "override",
            "override@answers",
            "id",
            "aaa",
            "width",
        ];
        // A schema whose body is made of slots, placed among the positional
        // fields, so that the slots come in `order` twice.
        let name = |n: &str| Name::new(n).expect("a name");
        let mut slotted = ElementSchema::new(name("problem"), ElementKind::Block);
        slotted.fields = [
            folio_component::FieldDecl::required(name("marks"), FieldType::Int),
            folio_component::FieldDecl::required(name("title"), FieldType::Str),
        ]
        .into_iter()
        .collect();
        slotted.positional = [name("title"), name(BODY)].into_iter().collect();
        slotted.body = Body::Slots(
            ["statement", "hint", "answer"]
                .into_iter()
                .map(|slot| folio_component::SlotDecl::new(name(slot), ContentKind::Blocks))
                .collect(),
        );
        let schemas = builtins()
            .iter()
            .map(|builtin| &builtin.schema)
            .chain(std::iter::once(&slotted));
        for schema in schemas {
            let slot_names: Vec<String> = match &schema.body {
                Body::Slots(slots) => slots.iter().map(|s| s.name.as_str().to_string()).collect(),
                _ => Vec::new(),
            };
            let mut keys: Vec<String> = schema
                .positional
                .iter()
                .chain(schema.fields.iter().map(|decl| &decl.name))
                .map(|name| name.as_str().to_string())
                .collect();
            keys.push(BODY.to_string());
            keys.extend(slot_names);
            keys.extend(extra.iter().map(|key| key.to_string()));
            keys.sort();
            keys.dedup();
            // A few fixed shuffles of the keys, and subsets of them.
            for seed in 0..8usize {
                let mut shuffled = keys.clone();
                let len = shuffled.len();
                for i in 0..len {
                    shuffled.swap(i, (i * 7 + seed * 13 + 3) % len);
                }
                let take = len - (seed % 3);
                let mut fields = Dict::new();
                for (n, key) in shuffled.iter().take(take).enumerate() {
                    fields.insert(key.as_str().into(), Value::Int(n as i64));
                }
                let new = canonical_fields(schema, fields.clone());
                let old = by_removal(schema, fields);
                let order = |dict: &Dict| -> Vec<String> {
                    dict.iter().map(|(key, _)| key.to_string()).collect()
                };
                assert_eq!(order(&new), order(&old), "{:?}, seed {seed}", schema.name);
                assert!(new == old);
            }
        }
    }
}
