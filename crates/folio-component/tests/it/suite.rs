//! The conformance suite's API (SPEC §3.5, §14.2), run on a toy host that
//! stands in for the compiler: a component that keeps the contracts
//! passes, and each kind of fault, in the component or in the host's
//! incremental behaviour, fails the check that looks for it.

use std::collections::HashMap;
use std::sync::atomic::{AtomicU64, Ordering};

use ecow::{EcoString, EcoVec};
use folio_component::conformance::{
    Built, Check, Host, Observed, Probe, Report, Reported, Sample, Suite,
};
use folio_component::{
    AggregateDecl, Component, ComponentManifest, ComponentName, Declarations, ElementKind,
    ElementSchema, FieldDecl, FieldType, Instance, InstanceTree, LintDiagnostic, LintReads,
    Location, Name, QualifiedName, SourceRef, Target, Value,
};

fn name(text: &str) -> Name {
    Name::new(text).unwrap()
}

/// What the toy component does wrong, if anything.
#[derive(Clone, Copy, Default)]
struct Faults {
    /// Its declarations differ from copy to copy.
    declarations: bool,
    /// Its aggregate answers the same view differently each time.
    impure: bool,
    /// It declares an element that no sample uses.
    unused_element: bool,
    /// Its lint panics on a question with no marks.
    panics: bool,
}

/// How many toy components have been made, which their faulty
/// declarations differ by.
static MADE: AtomicU64 = AtomicU64::new(0);

/// How often a faulty aggregate has run, which its answers differ by.
static CALLS: AtomicU64 = AtomicU64::new(0);

/// A toy component: questions with `marks`, which its lint and aggregate
/// read, and a `topic`, which neither reads.
struct Quiz {
    faults: Faults,
    made: u64,
}

impl Quiz {
    fn new(faults: Faults) -> Self {
        Self {
            faults,
            made: MADE.fetch_add(1, Ordering::SeqCst),
        }
    }
}

fn marks(instance: &Instance) -> i64 {
    match instance.field("marks") {
        Some(Value::Int(m)) => *m,
        _ => 0,
    }
}

impl Component for Quiz {
    fn manifest(&self) -> ComponentManifest {
        ComponentManifest::new(
            ComponentName::new("quiz").unwrap(),
            semver::Version::new(0, 0, 0),
            [Target::Pdf],
        )
    }

    fn declarations(&self) -> Declarations {
        let mut question = ElementSchema::new(name("question"), ElementKind::Block);
        question.fields = EcoVec::from([
            FieldDecl::with_default(name("marks"), FieldType::Int, Value::Int(0)),
            FieldDecl::with_default(name("topic"), FieldType::Str, Value::Str("".into())),
        ]);
        let mut declarations = Declarations::new();
        declarations.elements = EcoVec::from([question]);
        if self.faults.unused_element {
            let hint = ElementSchema::new(name("hint"), ElementKind::Block);
            declarations.elements.push(hint);
        }
        declarations.aggregates =
            EcoVec::from([AggregateDecl::new(name("total")).reading([name("marks")])]);
        declarations.lint_reads = LintReads::Fields(EcoVec::from([name("marks")]));
        if self.faults.declarations {
            declarations.stylesheet = Some(format!("/* copy {} */\n", self.made).into());
        }
        declarations
    }

    fn lint(&self, view: &InstanceTree) -> EcoVec<LintDiagnostic> {
        view.iter()
            .filter(|q| marks(q) == 0)
            .map(|q| {
                assert!(!self.faults.panics, "a question without marks");
                LintDiagnostic::warning(name("no-marks"), q.location, "no marks")
            })
            .collect()
    }

    fn aggregate(&self, _: &str, view: &InstanceTree) -> Option<Value> {
        let extra = if self.faults.impure {
            CALLS.fetch_add(1, Ordering::SeqCst) as i64
        } else {
            0
        };
        Some(Value::Int(view.iter().map(marks).sum::<i64>() + extra))
    }
}

/// What the toy host does wrong, if anything.
#[derive(Clone, Copy, Default)]
struct HostFaults {
    /// It calls the component again for every build, without memoising
    /// by view.
    unmemoised: bool,
    /// Its views hold the `topic`, which the component does not read.
    unread_fields: bool,
    /// Each output differs from the last.
    nondeterministic: bool,
}

/// A toy compiler. A sample's `main` source has a question a line, `marks
/// topic`; a build lints the questions and writes their total, memoising
/// the component's calls by view as the core does, on the targets of the
/// manifest's one line.
struct ToyHost {
    faults: HostFaults,
    component: Option<Observed>,
    sources: HashMap<EcoString, EcoString>,
    targets: Vec<Target>,
    lints: HashMap<InstanceTree, EcoVec<LintDiagnostic>>,
    totals: HashMap<InstanceTree, Option<Value>>,
    builds: u64,
}

impl ToyHost {
    fn new(faults: HostFaults) -> Self {
        Self {
            faults,
            component: None,
            sources: HashMap::new(),
            targets: Vec::new(),
            lints: HashMap::new(),
            totals: HashMap::new(),
            builds: 0,
        }
    }

    fn view(&self) -> InstanceTree {
        let text = self.sources.get("main").cloned().unwrap_or_default();
        InstanceTree::new(text.lines().enumerate().filter_map(|(i, line)| {
            let mut words = line.split_whitespace();
            let marks: i64 = words.next()?.parse().ok()?;
            let mut question = Instance::new(
                QualifiedName::qualified(name("quiz"), name("question")),
                Location {
                    source: SourceRef(i as u64),
                    instance: 0,
                },
            );
            question.fields = EcoVec::from([(name("marks"), Value::Int(marks))]);
            if self.faults.unread_fields {
                let topic = words.next().unwrap_or_default();
                question
                    .fields
                    .push((name("topic"), Value::Str(topic.into())));
            }
            Some(question)
        }))
    }
}

impl Host for ToyHost {
    fn load(&mut self, component: Observed, sample: &Sample) -> Result<(), String> {
        self.component = Some(component);
        self.sources = sample.files.iter().cloned().collect();
        self.targets = sample
            .manifest
            .split_whitespace()
            .map(|t| Target::from_name(t).ok_or(format!("no target {t}")))
            .collect::<Result<_, _>>()?;
        self.lints.clear();
        self.totals.clear();
        Ok(())
    }

    fn builds(&self) -> Vec<(Option<Name>, Target)> {
        self.targets.iter().map(|t| (None, *t)).collect()
    }

    fn entry(&self) -> Option<EcoString> {
        Some("main".into())
    }

    fn stylesheet(&self) -> Option<EcoString> {
        None
    }

    fn source(&self, path: &str) -> Option<EcoString> {
        self.sources.get(path).cloned()
    }

    fn set_source(&mut self, path: &str, text: &str) -> Result<(), String> {
        self.sources.insert(path.into(), text.into());
        Ok(())
    }

    fn compile(&mut self, _: Option<&Name>, target: Target) -> Built {
        let view = self.view();
        let component = self.component.clone().unwrap();
        if self.faults.unmemoised {
            self.lints.clear();
            self.totals.clear();
        }
        let lints = self
            .lints
            .entry(view.clone())
            .or_insert_with(|| component.lint(&view))
            .clone();
        let total = self
            .totals
            .entry(view.clone())
            .or_insert_with(|| component.aggregate("total", &view))
            .clone();
        self.builds += 1;
        let mut output = format!("{target:?} {total:?}");
        if self.faults.nondeterministic {
            output += &format!(" build {}", self.builds);
        }
        let diagnostics = lints
            .iter()
            .map(|l| Reported::new(false, Some("quiz.no-marks".into()), l.message.clone()))
            .collect();
        let output = (target != Target::Live).then(|| output.into_bytes());
        Built::new(output, diagnostics)
    }

    fn compile_parallel(&mut self, builds: &[(Option<Name>, Target)]) -> Vec<Built> {
        builds
            .iter()
            .map(|(variant, target)| self.compile(variant.as_ref(), *target))
            .collect()
    }
}

const TARGETS: &str = "pdf docx pptx live";
const TEXT: &str = "2 forces\n3 energy\n";

fn sample() -> Sample {
    Sample::new("quiz", TARGETS)
        .file("main", TEXT)
        .probe(Probe::read("main", "2 forces", "4 forces"))
}

fn run(faults: Faults, host: HostFaults, sample: Sample) -> Report {
    Suite::new(move || Quiz::new(faults))
        .threads(false)
        .sample(sample)
        .run(&mut ToyHost::new(host))
}

/// The failures of one check, as text.
fn failures(report: &Report, check: Check) -> Vec<String> {
    report.of(check).map(|f| f.to_string()).collect()
}

#[test]
fn a_component_that_keeps_the_contracts_passes() {
    let report = run(Faults::default(), HostFaults::default(), sample());
    report.assert_passed();
}

#[test]
fn declarations_that_differ_between_copies_fail() {
    let faults = Faults {
        declarations: true,
        ..Faults::default()
    };
    let report = run(faults, HostFaults::default(), sample());
    assert_eq!(
        failures(&report, Check::Declarations),
        ["declarations: the declarations differ between calls or copies of the component"]
    );
}

#[test]
fn an_impure_call_fails_determinism() {
    let faults = Faults {
        impure: true,
        ..Faults::default()
    };
    let report = run(faults, HostFaults::default(), sample());
    let failures = failures(&report, Check::Determinism);
    assert!(
        failures
            .iter()
            .any(|f| f.contains("the aggregate `total` answered the same input differently")),
        "{failures:?}"
    );
}

#[test]
fn outputs_that_differ_between_builds_fail_determinism() {
    let host = HostFaults {
        nondeterministic: true,
        ..HostFaults::default()
    };
    let report = run(Faults::default(), host, sample());
    let failures = failures(&report, Check::Determinism);
    assert!(
        failures.contains(
            &"determinism (quiz): the build for pdf writes other bytes when built in parallel"
                .into()
        ),
        "{failures:?}"
    );
}

#[test]
fn a_panic_or_a_missing_target_or_element_fails_totality() {
    let faults = Faults {
        panics: true,
        unused_element: true,
        ..Faults::default()
    };
    let sample = Sample::new("quiz", "pdf docx").file("main", "0 forces\n");
    let report = run(faults, HostFaults::default(), sample);
    let failures = failures(&report, Check::Totality);
    assert!(
        failures.contains(
            &"totality (quiz): the build for pdf panicked: a question without marks".into()
        ),
        "{failures:?}"
    );
    assert!(
        failures.contains(&"totality: no sample builds for pptx".into()),
        "{failures:?}"
    );
    assert!(
        failures.contains(&"totality: no sample builds for live".into()),
        "{failures:?}"
    );
    assert!(
        failures.contains(
            &"totality: no sample shows `hint` in any build, so its fallbacks are not checked"
                .into()
        ),
        "{failures:?}"
    );
}

#[test]
fn errors_fail_totality_unless_allowed() {
    struct Erring(ToyHost);
    impl Host for Erring {
        fn load(&mut self, component: Observed, sample: &Sample) -> Result<(), String> {
            self.0.load(component, sample)
        }
        fn builds(&self) -> Vec<(Option<Name>, Target)> {
            self.0.builds()
        }
        fn entry(&self) -> Option<EcoString> {
            self.0.entry()
        }
        fn stylesheet(&self) -> Option<EcoString> {
            self.0.stylesheet()
        }
        fn source(&self, path: &str) -> Option<EcoString> {
            self.0.source(path)
        }
        fn set_source(&mut self, path: &str, text: &str) -> Result<(), String> {
            self.0.set_source(path, text)
        }
        fn compile(&mut self, variant: Option<&Name>, target: Target) -> Built {
            let mut built = self.0.compile(variant, target);
            let error = Reported::new(true, Some("overflow".into()), "too big");
            built.diagnostics.push(error);
            built
        }
        fn compile_parallel(&mut self, builds: &[(Option<Name>, Target)]) -> Vec<Built> {
            let built = self.0.compile_parallel(builds);
            built
                .into_iter()
                .map(|mut b| {
                    let error = Reported::new(true, Some("overflow".into()), "too big");
                    b.diagnostics.push(error);
                    b
                })
                .collect()
        }
    }
    let suite = || Suite::new(|| Quiz::new(Faults::default())).threads(false);
    let report = suite()
        .sample(sample())
        .run(&mut Erring(ToyHost::new(HostFaults::default())));
    assert!(
        failures(&report, Check::Totality)
            .contains(&"totality (quiz): the build for docx: error[overflow]: too big".into()),
        "{report:?}"
    );
    let report = suite()
        .sample(sample().allow("overflow"))
        .run(&mut Erring(ToyHost::new(HostFaults::default())));
    report.assert_passed();
}

#[test]
fn calls_that_run_again_with_the_same_view_fail() {
    let host = HostFaults {
        unmemoised: true,
        ..HostFaults::default()
    };
    let report = run(Faults::default(), host, sample());
    let failures = failures(&report, Check::Incremental);
    assert!(
        failures.contains(
            &"incremental (quiz): the lints ran again in the first builds with a view it had \
              run with"
                .into()
        ),
        "{failures:?}"
    );
}

#[test]
fn an_edit_to_a_field_it_does_not_read_runs_nothing_again() {
    let sample = || sample().probe(Probe::unread("main", "2 forces", "2 waves"));
    // Views of the fields the component reads: the edit runs nothing.
    run(Faults::default(), HostFaults::default(), sample()).assert_passed();
    // Views with the field it does not read: the edit runs both again.
    let host = HostFaults {
        unread_fields: true,
        ..HostFaults::default()
    };
    let report = run(Faults::default(), host, sample());
    assert_eq!(
        failures(&report, Check::Incremental),
        [
            "incremental (quiz): the edit of `main` from \"2 forces\" to \"2 waves\" changes \
             nothing the component reads, but the lints (1×), the aggregate `total` (1×) ran \
             again"
        ]
    );
}

#[test]
fn a_read_probe_that_runs_nothing_fails() {
    let sample = Sample::new("quiz", TARGETS)
        .file("main", TEXT)
        .probe(Probe::read("main", "2 forces", "2 waves"));
    let report = run(Faults::default(), HostFaults::default(), sample);
    assert_eq!(
        failures(&report, Check::Incremental),
        [
            "incremental (quiz): the edit of `main` from \"2 forces\" to \"2 waves\" changes a \
             field the component reads, but none of its lints, aggregates or computed fields \
             ran again"
        ]
    );
}

#[test]
fn a_probe_that_does_not_apply_fails() {
    let sample = sample().probe(Probe::unread("main", "absent", "x"));
    let report = run(Faults::default(), HostFaults::default(), sample);
    assert_eq!(
        failures(&report, Check::Incremental),
        [
            "incremental (quiz): the edit of `main` from \"absent\" to \"x\": `main` does not hold `absent`"
        ]
    );
}
