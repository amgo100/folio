//! The editor-affordances extension point (SPEC §3.2, §12.4): inspector
//! forms, drag handles, snapping grids and insert-menu entries, checked
//! when a component registers.

use ecow::EcoVec;
use folio_component::{
    Abs, AffordanceDecl, Body, Component, ComponentManifest, ComponentName, ContentKind,
    Declarations, Edge, ElementKind, ElementSchema, FieldAffordance, FieldDecl, FieldType,
    HandleDecl, InsertCall, InsertEntry, InsertPiece, LocaleString, Name, Registry, SnapGrid,
    Steps, Target, Value, Widget,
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
    question.fields = EcoVec::from([
        FieldDecl::with_default(name("marks"), FieldType::Int, Value::None),
        FieldDecl::with_default(name("hard"), FieldType::Bool, Value::Bool(false)),
    ]);
    question.body = Body::Content(ContentKind::Blocks);
    let mut hint = ElementSchema::new(name("hint"), ElementKind::Inline);
    hint.fields = EcoVec::from([FieldDecl::required(name("text"), FieldType::Str)]);
    let mut d = Declarations::new();
    d.elements = EcoVec::from([question, hint]);
    d.locale_strings = EcoVec::from([
        LocaleString::new("en", name("form-marks"), "Marks"),
        LocaleString::new("en", name("insert-question"), "Question"),
    ]);
    d.affordances = EcoVec::from([AffordanceDecl::new(name("question"))
        .with_field(
            FieldAffordance::new(name("marks"), Widget::Spinner(Steps::new(1.0).from(0.0)))
                .labelled(name("form-marks")),
        )
        .with_handle(HandleDecl::new(
            name("marks"),
            Edge::Bottom,
            Steps::new(1.0),
        ))
        .with_grid(SnapGrid::square(Abs::pt(10.0)))]);
    d.insert_entries = EcoVec::from([InsertEntry::new(
        name("question"),
        name("insert-question"),
        InsertCall::new(name("question"))
            .field(name("marks"), "2")
            .piece(InsertPiece::Markup("Why?".into()))
            .piece(InsertPiece::Call(
                InsertCall::new(name("hint")).field(name("text"), "\"Think.\""),
            )),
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
fn affordances_register() {
    let mut registry = Registry::new();
    registry.register(Quiz(declarations())).unwrap();
    let quiz = registry.get("quiz").unwrap();
    let question = quiz.affordances("question").unwrap();
    assert_eq!(
        question.field("marks").unwrap().widget,
        Widget::Spinner(Steps::new(1.0).from(0.0))
    );
    assert!(quiz.affordances("hint").is_none());
    assert_eq!(quiz.insert_entries().len(), 1);
}

#[test]
fn affordances_are_checked() {
    let mut d = declarations();
    d.affordances.push(AffordanceDecl::new(name("question")));
    d.affordances.push(AffordanceDecl::new(name("ghost")));
    d.affordances.push(
        AffordanceDecl::new(name("hint"))
            .with_field(FieldAffordance::new(name("text"), Widget::Toggle))
            .with_field(FieldAffordance::new(name("nope"), Widget::Auto))
            .with_field(
                FieldAffordance::new(name("text"), Widget::Text).helped(name("missing-help")),
            )
            .with_handle(HandleDecl::new(name("text"), Edge::Right, Steps::new(0.0)))
            .with_grid(SnapGrid::new(Abs::pt(0.0), Abs::pt(1.0))),
    );
    let found = errors(d);
    let has = |text: &str| found.iter().any(|e| e.contains(text));
    assert!(
        has("the affordances of `question` are declared twice"),
        "{found:?}"
    );
    assert!(has("`ghost`, which is not an element"), "{found:?}");
    assert!(has("show the field `text` twice"), "{found:?}");
    assert!(has("a widget that does not fit"), "{found:?}");
    assert!(has("show `nope`, which is not a field"), "{found:?}");
    assert!(has("the locale string `missing-help`"), "{found:?}");
    assert!(has("sets `text`, which is not a number field"), "{found:?}");
    assert!(has("has steps or a length that are not valid"), "{found:?}");
    assert!(has("the snapping grid of `hint`"), "{found:?}");
    assert_eq!(found.len(), 9, "{found:?}");
}

#[test]
fn widget_ranges_are_checked() {
    let mut d = declarations();
    d.affordances =
        EcoVec::from([
            AffordanceDecl::new(name("question")).with_field(FieldAffordance::new(
                name("marks"),
                Widget::Slider(Steps::new(1.0).from(5.0).to(1.0)),
            )),
        ]);
    let found = errors(d);
    assert!(
        found
            .iter()
            .any(|e| e.contains("a range that is not valid")),
        "{found:?}"
    );
    assert_eq!(found.len(), 1, "{found:?}");
}

#[test]
fn insert_entries_are_checked() {
    let mut d = declarations();
    d.insert_entries.push(d.insert_entries[0].clone());
    d.insert_entries.push(InsertEntry::new(
        name("broken"),
        name("no-such-label"),
        InsertCall::new(name("question"))
            .field(name("marks"), "1")
            .field(name("marks"), " ")
            .field(name("colour"), "red")
            .piece(InsertPiece::Call(
                InsertCall::new(name("hint")).empty_body(),
            ))
            .piece(InsertPiece::Call(InsertCall::new(name("ghost")))),
    ));
    d.insert_entries.push(InsertEntry::new(
        name("bodiless"),
        name("insert-question"),
        InsertCall::new(name("question")),
    ));
    let found = errors(d);
    let has = |text: &str| found.iter().any(|e| e.contains(text));
    assert!(
        has("the insert entry `question` is declared twice"),
        "{found:?}"
    );
    assert!(has("the locale string `no-such-label`"), "{found:?}");
    assert!(has("gives `question`'s `marks` twice"), "{found:?}");
    assert!(has("gives `question`'s `marks` no value"), "{found:?}");
    assert!(
        has("the field `colour`, which it does not have"),
        "{found:?}"
    );
    assert!(
        has("does not give `hint` its required field `text`"),
        "{found:?}"
    );
    assert!(has("gives `hint` a body, though it has none"), "{found:?}");
    assert!(has("calls `ghost`, which is not an element"), "{found:?}");
    assert!(
        has("gives `question` no body, though it has one"),
        "{found:?}"
    );
    assert_eq!(found.len(), 9, "{found:?}");
}

#[test]
fn a_data_file_picker_is_only_for_any_value() {
    let mut d = declarations();
    d.affordances.push(
        AffordanceDecl::new(name("hint"))
            .with_field(FieldAffordance::new(name("text"), Widget::DataFile)),
    );
    let found = errors(d);
    assert!(
        found
            .iter()
            .any(|e| e.contains("a widget that does not fit")),
        "{found:?}"
    );
}
