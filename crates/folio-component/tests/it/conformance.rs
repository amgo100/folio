//! Conformance of a test component with the M2 interface additions (SPEC
//! §3.2, #337, #72): a default stylesheet, a lint over the instance view,
//! the lint diagnostics it returns, aggregates with the fields they
//! read, the layout types a component builds with constructors, and the
//! fallback chain of target mappings (SPEC §3.5).

use ecow::EcoVec;
use folio_component::{
    AggregateDecl, BODY, Body, Component, ComponentManifest, ComponentName, ComputedFieldDecl,
    ContentKind, Declarations, ElementKind, ElementSchema, FieldDecl, FieldType, Instance,
    InstanceTree, LintDiagnostic, LintReads, Location, Name, Part, QualifiedName, Registry,
    Severity, SourceRef, Target, Value,
};

fn name(text: &str) -> Name {
    Name::new(text).unwrap()
}

/// A small exam component: questions with parts, both with marks, a
/// default stylesheet, and the lint that a question's marks are the sum of
/// its parts' (SPEC §13.1).
struct Marks;

impl Component for Marks {
    fn manifest(&self) -> ComponentManifest {
        ComponentManifest::new(
            ComponentName::new("exam").unwrap(),
            semver::Version::new(0, 0, 0),
            [Target::Pdf],
        )
    }

    fn declarations(&self) -> Declarations {
        let element = |n: &str| {
            let mut schema = ElementSchema::new(name(n), ElementKind::Block);
            schema.fields = EcoVec::from([FieldDecl::required(name("marks"), FieldType::Int)]);
            schema.body = Body::Content(ContentKind::Blocks);
            schema
        };
        let mut declarations = Declarations::new();
        declarations.elements = EcoVec::from([element("question"), element("part")]);
        declarations.stylesheet = Some(
            "question { space-before: 1em; }\n\
             @variant exam { part { indent: 1em; } }\n"
                .into(),
        );
        declarations
    }

    fn lint(&self, view: &InstanceTree) -> EcoVec<LintDiagnostic> {
        let marks = |i: &Instance| match i.field("marks") {
            Some(Value::Int(m)) => *m,
            _ => 0,
        };
        let mut out = EcoVec::new();
        for question in view.iter().filter(|i| i.name.name.as_str() == "question") {
            let parts: Vec<&Instance> = question
                .children()
                .filter(|c| c.name.name.as_str() == "part")
                .collect();
            if parts.is_empty() {
                continue;
            }
            let sum: i64 = parts.iter().map(|p| marks(p)).sum();
            if sum != marks(question) {
                let mut diagnostic = LintDiagnostic::warning(
                    name("marks-sum"),
                    question.location,
                    format!(
                        "the question has {} marks, but its parts have {sum}",
                        marks(question)
                    ),
                )
                .with_field(name("marks"))
                .with_hint(format!("set `marks: {sum}`"));
                for part in parts {
                    diagnostic =
                        diagnostic.with_related(part.location, format!("{} marks", marks(part)));
                }
                out.push(diagnostic);
            }
        }
        out
    }
}

fn location(source: u64) -> Location {
    Location {
        source: SourceRef(source),
        instance: 0,
    }
}

fn instance(element: &str, source: u64, marks: i64, parts: Vec<Instance>) -> Instance {
    let mut out = Instance::new(
        QualifiedName::qualified(name("exam"), name(element)),
        location(source),
    );
    out.fields = EcoVec::from([(name("marks"), Value::Int(marks))]);
    out.parts = EcoVec::from([Part::new(name(BODY), parts)]);
    out
}

#[test]
fn a_component_with_a_default_stylesheet_registers() {
    let mut registry = Registry::new();
    registry.register(Marks).unwrap();
    let registered = registry.components().next().unwrap();
    assert!(registered.declarations.stylesheet.is_some());
}

#[test]
fn a_lint_reads_the_instance_view() {
    let view = InstanceTree::new([
        // 3 = 1 + 2: no diagnostic.
        instance(
            "question",
            1,
            3,
            vec![
                instance("part", 2, 1, vec![]),
                instance("part", 3, 2, vec![]),
            ],
        ),
        // 5 ≠ 2 + 2.
        instance(
            "question",
            4,
            5,
            vec![
                instance("part", 5, 2, vec![]),
                instance("part", 6, 2, vec![]),
            ],
        ),
        // No parts: nothing to check.
        instance("question", 7, 4, vec![]),
    ]);

    // Document order: an instance before the instances in its parts.
    let order: Vec<u64> = view.iter().map(|i| i.location.source.0).collect();
    assert_eq!(order, [1, 2, 3, 4, 5, 6, 7]);
    assert!(view.roots[2].part(BODY).unwrap().empty);

    let diagnostics = Marks.lint(&view);
    assert_eq!(diagnostics.len(), 1);
    let diagnostic = &diagnostics[0];
    assert_eq!(diagnostic.code.as_str(), "marks-sum");
    assert_eq!(diagnostic.severity, Severity::Warning);
    assert_eq!(diagnostic.at, location(4));
    assert_eq!(diagnostic.field, Some(name("marks")));
    assert_eq!(diagnostic.related.len(), 2);
    assert_eq!(diagnostic.related[0].at, location(5));
    assert_eq!(diagnostic.hints.as_slice(), ["set `marks: 4`"]);
}

#[test]
fn lints_default_to_none() {
    struct Plain;
    impl Component for Plain {
        fn manifest(&self) -> ComponentManifest {
            Marks.manifest()
        }
        fn declarations(&self) -> Declarations {
            Declarations::default()
        }
    }
    assert!(Plain.lint(&InstanceTree::default()).is_empty());
}

/// A component with the aggregate of total marks, reading `marks`.
struct Totals {
    aggregates: EcoVec<AggregateDecl>,
    lint_reads: LintReads,
}

impl Component for Totals {
    fn manifest(&self) -> ComponentManifest {
        ComponentManifest::new(
            ComponentName::new("exam").unwrap(),
            semver::Version::new(0, 0, 0),
            [Target::Pdf],
        )
    }

    fn declarations(&self) -> Declarations {
        let mut declarations = Marks.declarations();
        declarations.aggregates = self.aggregates.clone();
        declarations.lint_reads = self.lint_reads.clone();
        declarations
    }

    fn aggregate(&self, name: &str, view: &InstanceTree) -> Option<Value> {
        (name == "total-marks").then(|| {
            Value::Int(
                view.iter()
                    .filter(|i| i.name.name.as_str() == "question")
                    .map(|i| match i.field("marks") {
                        Some(Value::Int(m)) => *m,
                        _ => 0,
                    })
                    .sum(),
            )
        })
    }
}

fn totals(aggregates: impl IntoIterator<Item = AggregateDecl>) -> Totals {
    Totals {
        aggregates: aggregates.into_iter().collect(),
        lint_reads: LintReads::All,
    }
}

#[test]
fn an_aggregate_reads_the_instance_view() {
    let mut registry = Registry::new();
    registry
        .register(totals([
            AggregateDecl::new(name("total-marks")).reading([name("marks")])
        ]))
        .unwrap();
    let registered = registry.components().next().unwrap();
    let view = InstanceTree::new([
        instance("question", 1, 3, vec![instance("part", 2, 3, vec![])]),
        instance("question", 3, 4, vec![]),
    ]);
    assert_eq!(
        registered.aggregate("total-marks", &view),
        Some(Value::Int(7))
    );
    // The same view gives the same value (SPEC §3.5).
    assert_eq!(
        registered.aggregate("total-marks", &view),
        Some(Value::Int(7))
    );
    assert_eq!(registered.aggregate("unknown", &view), None);
    assert!(registered.aggregate_decl("total-marks").is_some());
}

#[test]
fn aggregates_default_to_none() {
    let mut registry = Registry::new();
    registry.register(Marks).unwrap();
    let registered = registry.components().next().unwrap();
    assert!(registered.declarations.aggregates.is_empty());
    assert_eq!(registered.declarations.lint_reads, LintReads::All);
    assert_eq!(
        registered.aggregate("total-marks", &InstanceTree::default()),
        None
    );
}

#[test]
fn aggregate_declarations_are_checked() {
    let errors = |component: Totals| {
        let mut registry = Registry::new();
        registry
            .register(component)
            .unwrap_err()
            .into_iter()
            .map(|e| e.message.to_string())
            .collect::<Vec<_>>()
    };
    let total = || AggregateDecl::new(name("total-marks")).reading([name("marks")]);
    assert_eq!(
        errors(totals([total(), total()])),
        ["aggregate `total-marks` is declared twice"]
    );
    assert_eq!(
        errors(totals([AggregateDecl::new(name("question"))])),
        ["aggregate `question` has the name of one of the component's elements"]
    );
    assert_eq!(
        errors(totals([
            AggregateDecl::new(name("total-marks")).reading([name("marks"), name("marks")])
        ])),
        ["aggregate `total-marks` reads `marks` twice"]
    );
    assert_eq!(
        errors(totals([
            AggregateDecl::new(name("total-marks")).reading([name("score")])
        ])),
        ["aggregate `total-marks` reads `score`, which no element of the component has"]
    );
    let mut lints = totals([]);
    lints.lint_reads = LintReads::Fields(EcoVec::from([name("score")]));
    assert_eq!(
        errors(lints),
        ["the lints read `score`, which no element of the component has"]
    );
    let mut twice = totals([]);
    twice.lint_reads = LintReads::Fields(EcoVec::from([name("marks"), name("marks")]));
    assert_eq!(errors(twice), ["the lints read `marks` twice"]);
    // The universal fields are every element's.
    let mut ids = totals([AggregateDecl::new(name("total-marks")).reading([name("id")])]);
    ids.lint_reads = LintReads::Fields(EcoVec::from([name("class")]));
    Registry::new().register(ids).unwrap();
}

/// The exam component with computed fields (SPEC §3.2, D-477-1).
struct Computed(EcoVec<ComputedFieldDecl>);

impl Component for Computed {
    fn manifest(&self) -> ComponentManifest {
        Marks.manifest()
    }

    fn declarations(&self) -> Declarations {
        let mut declarations = Marks.declarations();
        declarations.computed_fields = self.0.clone();
        declarations
    }

    fn compute(&self, element: &str, field: &str, instance: &Instance) -> Option<Value> {
        let marks = |i: &Instance| match i.field("marks") {
            Some(Value::Int(m)) => *m,
            _ => 0,
        };
        (element == "question" && field == "total")
            .then(|| Value::Int(instance.children().map(marks).sum()))
    }
}

/// A computed field is of one of the component's elements, has a name its
/// element does not declare, is declared once, and reads fields its
/// elements have; the core calls `compute` with the instance's view.
#[test]
fn computed_fields_are_checked_and_computed() {
    let errors = |decls: Vec<ComputedFieldDecl>| {
        let mut registry = Registry::new();
        registry
            .register(Computed(decls.into_iter().collect()))
            .unwrap_err()
            .into_iter()
            .map(|e| e.message.to_string())
            .collect::<Vec<_>>()
    };
    let total = || {
        ComputedFieldDecl::new(name("question"), name("total"), FieldType::Int)
            .reading([name("marks")])
    };
    assert_eq!(
        errors(vec![total(), total()]),
        ["computed field `total` of `question` is declared twice"]
    );
    assert_eq!(
        errors(vec![ComputedFieldDecl::new(
            name("figure"),
            name("total"),
            FieldType::Int
        )]),
        ["computed field `total` is of `figure`, which is not one of the component's elements"]
    );
    assert_eq!(
        errors(vec![ComputedFieldDecl::new(
            name("question"),
            name("marks"),
            FieldType::Int
        )]),
        ["computed field `marks` of `question` has the name of a field the element declares"]
    );
    assert_eq!(
        errors(vec![total().reading([name("score")])]),
        [
            "computed field `total` of `question` reads `score`, which no element of the component has"
        ]
    );

    assert_eq!(
        errors(vec![total().reading([name("marks"), name("marks")])]),
        ["computed field `total` of `question` reads `marks` twice"]
    );
    assert_eq!(
        errors(vec![ComputedFieldDecl::new(
            name("question"),
            name("total"),
            FieldType::Content
        )]),
        [
            "computed field `total` of `question` has the type content, which a component cannot compute"
        ]
    );

    let mut registry = Registry::new();
    registry
        .register(Computed(EcoVec::from([total()])))
        .unwrap();
    let registered = registry.components().next().unwrap();
    assert!(registered.computed_field("question", "total").is_some());
    let question = instance(
        "question",
        1,
        0,
        vec![
            instance("part", 2, 3, vec![]),
            instance("part", 3, 2, vec![]),
        ],
    );
    assert_eq!(
        registered.compute("question", "total", &question),
        Some(Value::Int(5))
    );
    // A component without computed fields computes none.
    let mut plain = Registry::new();
    plain.register(Marks).unwrap();
    let marks = plain.components().next().unwrap();
    assert_eq!(marks.compute("question", "total", &question), None);
}

/// A component builds the layout types of the interface with constructors
/// and matches items with an arm for kinds added later, so a field or kind
/// added in a later compiler version does not break it (SPEC §3.2, D-587-1).
#[test]
fn layout_types_are_built_with_constructors() {
    use folio_component::{
        Abs, Fragment, FragmentItem, Image, ImageBox, ImageFormat, ObjectBox, Point, Size,
    };
    let size = Size::new(Abs::pt(20.0), Abs::pt(10.0));
    let object = ObjectBox::new(size, Abs::pt(8.0), location(7));
    assert_eq!(
        (object.size, object.baseline, object.location),
        (size, Abs::pt(8.0), location(7))
    );
    let image = Image::new(std::sync::Arc::from(&b"png"[..]), ImageFormat::Png);
    let figure = ImageBox::new(size, image.clone(), location(8));
    assert_eq!(
        (figure.size, &figure.image, figure.location),
        (size, &image, location(8))
    );
    let mut fragment = Fragment::new(size).with_location(location(6));
    fragment.push(Point::zero(), FragmentItem::Object(object));
    fragment.push(Point::zero(), FragmentItem::Image(figure));
    let boxes: Vec<Location> = fragment
        .items
        .iter()
        .filter_map(|(_, item)| match item {
            FragmentItem::Object(object) => Some(object.location),
            FragmentItem::Image(image) => Some(image.location),
            _ => None,
        })
        .collect();
    assert_eq!(boxes, [location(7), location(8)]);
}

/// Totality (SPEC §3.5): every element of a registered component resolves
/// to a mapping on every target, whatever the facts of its instance, and
/// the component's own only where it maps the element to the target or the
/// core lays the target out.
#[test]
fn every_element_has_a_mapping_on_every_target() {
    use folio_component::{
        ExportClass, Fallback, MAPPED_TARGETS, Mapping, MappingDecl, MappingFacts, resolve_mapping,
    };
    let mut registry = Registry::new();
    registry.register(Marks).unwrap();
    let registered = registry.get("exam").unwrap();
    let facts = [
        MappingFacts::new(None, false),
        MappingFacts::new(None, true),
        MappingFacts::new(Some(ExportClass::Graphic), true),
    ];
    for element in registered.elements() {
        let (targets, fallback) = registered.mapping(element.name.as_str());
        assert_eq!(fallback, Fallback::Export);
        for &target in Target::ALL {
            for facts in facts {
                let mapping = resolve_mapping(target, targets, fallback, facts);
                let own = targets.contains(&target) || !MAPPED_TARGETS.contains(&target);
                assert_eq!(mapping == Mapping::Component, own, "{target} {facts:?}");
            }
        }
    }
    // A declaration narrows the targets of one element.
    struct Narrowed;
    impl Component for Narrowed {
        fn manifest(&self) -> ComponentManifest {
            Marks.manifest()
        }
        fn declarations(&self) -> Declarations {
            let mut declarations = Marks.declarations();
            declarations.mappings =
                EcoVec::from([MappingDecl::new(name("question"), [Target::Pptx])
                    .with_fallback(Fallback::Text)]);
            declarations
        }
    }
    let mut registry = Registry::new();
    registry.register(Narrowed).unwrap();
    let registered = registry.get("exam").unwrap();
    let (targets, fallback) = registered.mapping("question");
    let facts = MappingFacts::new(Some(ExportClass::Block), true);
    assert_eq!(
        resolve_mapping(Target::Pptx, targets, fallback, facts),
        Mapping::Component
    );
    assert_eq!(
        resolve_mapping(Target::Docx, targets, fallback, facts),
        Mapping::Text
    );
}
