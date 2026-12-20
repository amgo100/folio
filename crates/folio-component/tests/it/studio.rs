//! Studio contributions (SPEC §3.2, §12.4, #1563): status items, summary
//! panels, commands and variant roles, plain data checked when a
//! component registers.

use ecow::EcoVec;
use folio_component::{
    AggregateDecl, Body, ColumnValue, CommandAction, CommandDecl, Component, ComponentManifest,
    ComponentName, ComputedFieldDecl, ContentKind, Declarations, ElementKind, ElementSchema,
    FieldDecl, FieldType, InsertCall, InsertEntry, LocaleString, Name, Registry, StatusItemDecl,
    SummaryColumn, SummaryPanelDecl, Target, Value, VariantRoleDecl,
};

fn name(text: &str) -> Name {
    Name::new(text).unwrap()
}

/// A component of questions, whose declarations a test sets.
struct Quiz(Declarations);

impl Component for Quiz {
    fn manifest(&self) -> ComponentManifest {
        ComponentManifest::new(
            ComponentName::new("quiz").unwrap(),
            semver::Version::new(0, 0, 0),
            [Target::Pdf],
        )
    }

    fn declarations(&self) -> Declarations {
        self.0.clone()
    }
}

fn declarations() -> Declarations {
    let mut question = ElementSchema::new(name("question"), ElementKind::Block);
    question.fields = EcoVec::from([FieldDecl::with_default(
        name("marks"),
        FieldType::Int,
        Value::None,
    )]);
    question.body = Body::Content(ContentKind::Blocks);
    let mut d = Declarations::new();
    d.elements = EcoVec::from([question]);
    d.aggregates = EcoVec::from([AggregateDecl::new(name("total")).reading([name("marks")])]);
    d.computed_fields =
        EcoVec::from([
            ComputedFieldDecl::new(name("question"), name("sum"), FieldType::Number)
                .reading([name("marks")]),
        ]);
    d.locale_strings = ["marks", "questions", "number", "insert", "paper", "two"]
        .into_iter()
        .map(|key| LocaleString::new("en", name(key), key))
        .collect();
    d.insert_entries = EcoVec::from([InsertEntry::new(
        name("question"),
        name("insert"),
        InsertCall::new(name("question")).empty_body(),
    )]);
    d.studio.status_items = EcoVec::from([StatusItemDecl::new(
        name("total"),
        name("marks"),
        name("total"),
    )]);
    d.studio.summary_panels = EcoVec::from([SummaryPanelDecl::new(
        name("questions"),
        name("questions"),
        [name("question")],
    )
    .column(SummaryColumn::new(name("number"), ColumnValue::Number))
    .column(SummaryColumn::new(
        name("marks"),
        ColumnValue::Field(EcoVec::from([name("sum"), name("marks")])),
    ))]);
    d.studio.commands = EcoVec::from([
        CommandDecl::new(
            name("new"),
            name("insert"),
            CommandAction::Insert(name("question")),
        ),
        CommandDecl::new(
            name("two"),
            name("two"),
            CommandAction::SetField {
                element: name("question"),
                field: name("marks"),
                value: "2".into(),
            },
        ),
    ]);
    d.studio.variant_roles = EcoVec::from([VariantRoleDecl::new(
        name("paper"),
        name("paper"),
        [0x2f, 0x5b, 0xd3],
    )]);
    d
}

fn errors(declarations: Declarations) -> Vec<String> {
    match Registry::new().register(Quiz(declarations)) {
        Ok(()) => Vec::new(),
        Err(errors) => errors.iter().map(|e| e.to_string()).collect(),
    }
}

#[test]
fn contributions_register() {
    let mut registry = Registry::new();
    registry.register(Quiz(declarations())).unwrap();
    let quiz = registry.get("quiz").unwrap();
    let studio = quiz.studio();
    assert!(!studio.is_empty());
    assert_eq!(studio.status_items.len(), 1);
    assert_eq!(studio.variant_roles[0].hex(), "#2f5bd3");
    assert!(folio_component::StudioContributions::new().is_empty());
}

#[test]
fn contributions_are_checked() {
    let mut d = declarations();
    let studio = &mut d.studio;
    studio.status_items.push(studio.status_items[0].clone());
    studio.status_items.push(StatusItemDecl::new(
        name("ghost"),
        name("no-word"),
        name("nothing"),
    ));
    studio.summary_panels.push(studio.summary_panels[0].clone());
    studio.summary_panels.push(
        SummaryPanelDecl::new(name("empty"), name("questions"), []).column(SummaryColumn::new(
            name("number"),
            ColumnValue::Field(EcoVec::new()),
        )),
    );
    studio.summary_panels.push(
        SummaryPanelDecl::new(
            name("wrong"),
            name("questions"),
            [name("question"), name("question"), name("answer")],
        )
        .column(SummaryColumn::new(
            name("number"),
            ColumnValue::Field(EcoVec::from([name("colour")])),
        )),
    );
    studio.commands.push(CommandDecl::new(
        name("bad-insert"),
        name("insert"),
        CommandAction::Insert(name("nothing")),
    ));
    studio.commands.push(CommandDecl::new(
        name("bad-element"),
        name("insert"),
        CommandAction::SetField {
            element: name("answer"),
            field: name("marks"),
            value: "1".into(),
        },
    ));
    studio.commands.push(CommandDecl::new(
        name("bad-field"),
        name("insert"),
        CommandAction::SetField {
            element: name("question"),
            field: name("colour"),
            value: "1".into(),
        },
    ));
    studio.commands.push(CommandDecl::new(
        name("no-value"),
        name("insert"),
        CommandAction::SetField {
            element: name("question"),
            field: name("marks"),
            value: " ".into(),
        },
    ));
    studio.variant_roles.push(studio.variant_roles[0].clone());
    let found = errors(d);
    let has = |text: &str| found.iter().any(|e| e.contains(text));
    for expected in [
        "the status item `total` is declared twice",
        "the status item `ghost` is shown as the locale string `no-word`",
        "shows the aggregate `nothing`, which is not one of this component's",
        "the summary panel `questions` is declared twice",
        "the summary panel `empty` lists no elements",
        "a column of the summary panel `empty` shows a field but names none",
        "the summary panel `wrong` lists `question` twice",
        "lists `answer`, which is not an element of this component",
        "shows `colour`, which is not a field of any element it lists",
        "inserts `nothing`, which is not one of this component's insert entries",
        "sets a field of `answer`, which is not an element of this component",
        "sets `colour`, which is not a field of `question`",
        "sets `question`'s `marks` to no value",
        "the variant `paper` is given a role twice",
    ] {
        assert!(has(expected), "{expected}: {found:?}");
    }
    assert_eq!(found.len(), 14, "{found:?}");
}
