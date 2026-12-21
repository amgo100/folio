//! The component conformance suite (SPEC §3.5, §14.2): checks that a
//! component keeps the contracts every component keeps, run by the
//! component's own integration tests with sample documents.
//!
//! A test builds a [`Suite`] from a function that makes the component and
//! one or more [`Sample`]s, documents that use its elements, and runs it on
//! a [`Host`], the compiler that builds them. The host is the one part that
//! needs the compiler: this crate depends on no other part of the core, so
//! the compiler's host lives beside the tests that run the suite (Folio's
//! own is `folio_testkit::conformance::FolioHost`).
//!
//! ```ignore
//! #[test]
//! fn the_exam_conforms() {
//!     Suite::new(Exam::new)
//!         .sample(Sample::new("paper", MANIFEST).file("main.fol", PAPER))
//!         .run(&mut FolioHost::new())
//!         .assert_passed();
//! }
//! ```
//!
//! The suite runs these [`Check`]s:
//!
//! - **Declarations**: the component's manifest and declarations are the
//!   same each time it is made and asked, and it registers.
//! - **Determinism**: every build of every sample gives the same output
//!   bytes and diagnostics on fresh worlds, built one at a time and in
//!   parallel, after edits and their reverts, and in a child process of
//!   the test with another number of threads, another time zone and
//!   another locale; and every call the component answers twice with the
//!   same input gives the same answer.
//! - **Totality**: every build of every sample, each variant on each
//!   target its manifest lists, builds without a panic or an error,
//!   writing a file where the target writes one; the samples build for
//!   every target, those the component does not map included; and every
//!   element the component declares appears in some build, so that its
//!   fallbacks are checked.
//! - **Incremental**: the calls keyed by an instance view (lints,
//!   aggregates and computed fields) run at most once per view on a world;
//!   an edit that changes nothing the component reads (text outside its
//!   instances, a paint property on each of its elements, and the
//!   [`Probe::unread`] edits a sample adds) runs none of them again; and
//!   a [`Probe::read`] edit, which changes a field they read, runs one
//!   again.
//!
//! - **Containers**: each layout container the component declares keeps
//!   the contract of §3.3, driven through regions of several shapes by a
//!   stand-in for the core (the `containers` module): it makes progress
//!   on a fresh region, returns `Done` only with the part that ends its
//!   flow and `NoFit` where nothing fits, keeps states that hold only the
//!   core's positions, is pure, asks for no negative region, names its
//!   flow's instance
//!   on its fragment and places the core's parts unchanged, and ends its
//!   flow on regions of no height, regions one line tall and regions whose
//!   parts a float takes whole. [`check_containers`] runs it alone, without
//!   a host.
//!
//! - **Replay**: each dynamic element's runtime behaviour (§10.5), on the
//!   instances a test gives ([`Suite::instance`]) and one with its fields
//!   at their defaults, is driven through a scripted event log (a step,
//!   pointer input, keys, every kind of trigger, its published values as
//!   bound inputs, the presenter's controls where it accepts them, and
//!   ticks at the rate it asks for, then to the end of the longest time it
//!   publishes) on two copies of the component and twice on one, and reaches the same states, views and tick rates each
//!   time, without a panic; its view after `init` publishes each value at
//!   its default, its views are only in the states and publish only the
//!   values its signature declares, and a press count never goes down.
//!   What a graphic generator draws of it is the same items in every view.
//!   [`check_replay`] runs it alone, without a host.
//!
//! - **Affordances**: each insert-menu entry the component declares (SPEC
//!   §3.2, §12.4), written at the end of each sample's entry file, builds
//!   every build of the sample without an error. The registry has checked
//!   the rest of its editor affordances when it registers.
//!
//! - **Maths**: each maths function the component declares (SPEC §3.2,
//!   §8.4), called with the calls a test gives ([`Suite::math_call`]) and
//!   with arguments made from its parameters' kinds, on two copies of the
//!   component and twice on one, answers alike each time and without a
//!   panic, with nodes the core can hold
//!   ([`check_math_output`](crate::check_math_output)) or an
//!   error about a parameter it has; and a name it does not declare gets
//!   no answer. [`check_maths`] runs it alone, without a host.

use std::cell::Cell;
use std::collections::{BTreeMap, BTreeSet, HashMap};
use std::fmt::{self, Debug, Display, Formatter, Write as _};
use std::hash::{BuildHasher, DefaultHasher, Hash, Hasher, RandomState};
use std::panic::{AssertUnwindSafe, catch_unwind};
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, PoisonError};

use ecow::{EcoString, EcoVec, eco_format};

use crate::component::{Component, ComponentManifest, Declarations};
use crate::container::LayoutContainer;
use crate::export::ExportBlock;
use crate::furniture::PageView;
use crate::graphic::{Graphic, GraphicCx};
use crate::instance::{Instance, InstanceTree};
use crate::lint::LintDiagnostic;
use crate::names::{Name, Target};
use crate::registry::Registry;
use crate::runtime::RuntimeBehaviour;
use crate::value::Value;

mod containers;
mod maths;
mod replay;

/// The environment variable that makes a run of the suite the child of
/// another: it names the directory the child writes its builds to.
pub const CHILD_ENV: &str = "FOLIO_CONFORMANCE_CHILD";

/// The environment variable that tells the child process which run of a
/// suite in its test it builds for, counted from 0, where a test runs
/// several.
const RUN_ENV: &str = "FOLIO_CONFORMANCE_RUN";

thread_local! {
    /// The runs of a suite so far on this thread, so in this test.
    static RUNS: Cell<usize> = const { Cell::new(0) };
}

/// The suite: a component, the documents it is checked with, and which
/// checks run.
pub struct Suite {
    make: Box<dyn Fn() -> Arc<dyn Component>>,
    samples: Vec<Sample>,
    threads: bool,
    triggers: HashMap<EcoString, Vec<Value>>,
    instances: Vec<Instance>,
    math_calls: Vec<(EcoString, crate::MathArgs)>,
}

impl Debug for Suite {
    fn fmt(&self, f: &mut Formatter<'_>) -> fmt::Result {
        f.debug_struct("Suite")
            .field("component", &(self.make)().manifest().name)
            .field("samples", &self.samples)
            .field("threads", &self.threads)
            .finish()
    }
}

impl Suite {
    /// A suite for the component that `make` makes. The suite makes it
    /// more than once, to check that each copy declares the same.
    pub fn new<C: Component + 'static>(make: impl Fn() -> C + 'static) -> Self {
        Self {
            make: Box::new(move || Arc::new(make())),
            samples: Vec::new(),
            threads: true,
            triggers: HashMap::new(),
            instances: Vec::new(),
            math_calls: Vec::new(),
        }
    }

    /// The suite, calling the maths function `function` with `args` too,
    /// beside the arguments it makes from the parameters' kinds: a call
    /// that the function answers with nodes, where those would get an
    /// error.
    pub fn math_call(mut self, function: impl Into<EcoString>, args: crate::MathArgs) -> Self {
        self.math_calls.push((function.into(), args));
        self
    }

    /// The suite, checking the layout container `container` with the
    /// trigger values `values` rather than those it would pick from the
    /// type of the property that opens it (an `int` checks with 2 and 3).
    pub fn trigger(mut self, container: impl Into<EcoString>, values: Vec<Value>) -> Self {
        self.triggers.insert(container.into(), values);
        self
    }

    /// The suite, replaying the runtime behaviour of a dynamic element on
    /// one more instance, its fields as a document would give them
    /// ([`Check::Replay`]).
    pub fn instance(mut self, instance: Instance) -> Self {
        self.instances.push(instance);
        self
    }

    /// The suite, checking the component with one more sample.
    pub fn sample(mut self, sample: Sample) -> Self {
        self.samples.push(sample);
        self
    }

    /// The suite, with the child process of the determinism check (which
    /// builds the samples again with another number of threads) on, the
    /// default, or off. A host that is not the compiler, as in tests of
    /// the suite itself, turns it off.
    pub fn threads(mut self, threads: bool) -> Self {
        self.threads = threads;
        self
    }

    /// Runs every check on `host` and reports what failed.
    ///
    /// In the child process of the determinism check ([`CHILD_ENV`]), it
    /// only builds the samples and writes the builds for its parent, and
    /// reports nothing.
    pub fn run(&self, host: &mut dyn Host) -> Report {
        let mut report = Report::default();
        // The how-manieth run of a suite in this test, which the child
        // process of each run counts alike, so that only the run it was
        // started for builds.
        let run = RUNS.with(|runs| runs.replace(runs.get() + 1));
        if let Some(dir) = std::env::var_os(CHILD_ENV) {
            let asked = std::env::var(RUN_ENV).ok().and_then(|n| n.parse().ok());
            if asked == Some(run) {
                self.write_builds(host, Path::new(&dir), &mut report);
            }
            return report;
        }
        self.check_declarations(&mut report);
        containers::check(&*(self.make)(), &self.triggers, &mut report);
        replay::check(&*self.make, &self.instances, &mut report);
        maths::check(&*self.make, &self.math_calls, &mut report);
        if self.samples.is_empty() {
            report.fail(Check::Totality, None, "the suite has no samples");
            return report;
        }
        let mut answers = Answers::default();
        let mut seen = BTreeSet::new();
        let mut fresh = Vec::new();
        for sample in &self.samples {
            let builds = self.check_sample(host, sample, &mut report, &mut answers, &mut seen);
            fresh.push(builds);
            self.check_affordances(host, sample, &mut report);
        }
        let targets: BTreeSet<Target> = fresh.iter().flatten().map(|((_, t), _)| *t).collect();
        self.check_coverage(&seen, &targets, &mut report);
        if self.threads {
            self.check_threads(run, &fresh, &mut report);
        }
        report
    }

    /// The component, made afresh and wrapped to record its calls.
    fn observed(&self) -> Observed {
        Observed::new((self.make)())
    }

    /// Declarations: the same manifest and declarations from two copies
    /// of the component, and from one asked twice, and it registers.
    fn check_declarations(&self, report: &mut Report) {
        let (a, b) = ((self.make)(), (self.make)());
        let (manifest, declarations) = (a.manifest(), a.declarations());
        let same = |what: &str, equal: bool, hashes: (u64, u64), report: &mut Report| {
            if !equal || hashes.0 != hashes.1 {
                report.fail(
                    Check::Declarations,
                    None,
                    eco_format!("{what} differ between calls or copies of the component"),
                );
            }
        };
        same(
            "the manifests",
            manifest == b.manifest() && manifest == a.manifest(),
            (hash(&manifest), hash(&b.manifest())),
            report,
        );
        same(
            "the declarations",
            declarations == b.declarations() && declarations == a.declarations(),
            (hash(&declarations), hash(&b.declarations())),
            report,
        );
        // A generator reads the properties of its own component and the
        // core's, each once, never another component's (SPEC §3.2, §3.5).
        let namespace = manifest.namespace();
        for generator in &declarations.generators {
            if !declarations
                .elements
                .iter()
                .any(|e| e.name == generator.element)
            {
                report.fail(
                    Check::Declarations,
                    None,
                    eco_format!(
                        "the generator of `{}` draws no element of the component",
                        generator.element
                    ),
                );
            }
            for (i, read) in generator.reads.iter().enumerate() {
                if generator.reads[..i].contains(read) {
                    report.fail(
                        Check::Declarations,
                        None,
                        eco_format!(
                            "the generator of `{}` reads `{read}` twice",
                            generator.element
                        ),
                    );
                }
                if read.namespace.as_ref().is_some_and(|ns| *ns != namespace) {
                    report.fail(
                        Check::Declarations,
                        None,
                        eco_format!(
                            "the generator of `{}` reads `{read}`, a property of another \
                             component",
                            generator.element
                        ),
                    );
                }
            }
        }
        if let Err(errors) = Registry::new().register(self.observed()) {
            for error in errors {
                report.fail(
                    Check::Declarations,
                    None,
                    eco_format!("it does not register: {error}"),
                );
            }
        }
    }

    /// Affordances: each insert-menu entry the component declares,
    /// appended to the sample's entry file with its elements named by
    /// their namespace (in a `#slide` of its own for an input or a scope
    /// of inputs), builds every build of the sample without an error.
    fn check_affordances(&self, host: &mut dyn Host, sample: &Sample, report: &mut Report) {
        let component = (self.make)();
        let declarations = component.declarations();
        let entries = declarations.insert_entries.clone();
        if entries.is_empty() {
            return;
        }
        let namespace = component.manifest().namespace();
        let at = Some(&sample.name);
        if let Err(error) = host.load(self.observed(), sample) {
            report.fail(
                Check::Affordances,
                at,
                eco_format!("it does not load: {error}"),
            );
            return;
        }
        let Some(path) = host.entry() else { return };
        let Some(base) = host.source(&path) else {
            return;
        };
        let keys = host.builds();
        let name = |element: &Name| eco_format!("{namespace}.{element}");
        for entry in &entries {
            // An input, or a scope of inputs, stands only in a slide
            // (SPEC §10.6): it is appended in a slide of its own.
            let element = &entry.call.element;
            let in_slide = declarations.input_scopes.contains(element)
                || declarations
                    .runtime
                    .iter()
                    .any(|d| &d.element == element && d.input);
            let call = entry.call.markup(&name, "");
            let text = if in_slide {
                eco_format!("{base}\n\n#slide[\n{call}\n]\n")
            } else {
                eco_format!("{base}\n\n{call}\n")
            };
            if let Err(error) = host.set_source(&path, &text) {
                report.fail(
                    Check::Affordances,
                    at,
                    eco_format!(
                        "the insert entry `{}` cannot be inserted: {error}",
                        entry.name
                    ),
                );
                continue;
            }
            let builds = compile_each(host, &keys);
            let prefix = eco_format!("with the insert entry `{}` inserted, ", entry.name);
            check_builds(&builds, sample, Check::Affordances, &prefix, report);
        }
        if let Err(error) = host.set_source(&path, &base) {
            report.fail(
                Check::Affordances,
                at,
                eco_format!("it cannot be reverted: {error}"),
            );
        }
    }

    /// Every check of one sample but the child process's; returns the
    /// sample's builds on a fresh world, which the child's are compared
    /// with.
    fn check_sample(
        &self,
        host: &mut dyn Host,
        sample: &Sample,
        report: &mut Report,
        answers: &mut Answers,
        seen: &mut BTreeSet<Name>,
    ) -> Builds {
        let at = Some(&sample.name);

        // Totality, on a fresh world: every build the sample declares.
        let observed = self.observed();
        if let Err(error) = host.load(observed.clone(), sample) {
            report.fail(
                Check::Totality,
                at,
                eco_format!("it does not load: {error}"),
            );
            return Builds::new();
        }
        let keys = host.builds();
        let fresh = compile_each(host, &keys);
        check_builds(&fresh, sample, Check::Totality, "", report);
        let calls = observed.take();
        seen.extend(calls.iter().flat_map(|c| c.elements.iter().cloned()));
        check_calls(&calls, &[], "the first builds", at, report);
        answers.check(&calls, at, report);

        // Determinism and incremental behaviour, on another world: every
        // build in parallel, then each probe and its revert.
        let observed = self.observed();
        if let Err(error) = host.load(observed.clone(), sample) {
            report.fail(
                Check::Determinism,
                at,
                eco_format!("it does not load: {error}"),
            );
            return fresh;
        }
        let parallel = catch_unwind(AssertUnwindSafe(|| host.compile_parallel(&keys)));
        match parallel {
            Err(panic) => report.fail(
                Check::Determinism,
                at,
                eco_format!(
                    "the builds in parallel panicked: {}",
                    panic_message(&*panic)
                ),
            ),
            Ok(parallel) if parallel.len() != keys.len() => report.fail(
                Check::Determinism,
                at,
                eco_format!(
                    "the builds in parallel gave {} results for {} builds",
                    parallel.len(),
                    keys.len()
                ),
            ),
            Ok(parallel) => {
                let parallel = keys.iter().cloned().zip(parallel.into_iter().map(Ok));
                compare(&fresh, &parallel.collect(), "built in parallel", at, report);
            }
        }
        let mut before = observed.take();
        answers.check(&before, at, report);
        check_calls(&before, &[], "the builds in parallel", at, report);
        let probes = self.probes(host, sample);
        for (i, probe) in probes.iter().enumerate() {
            let Some(text) = host.source(&probe.path) else {
                report.fail(
                    Check::Incremental,
                    at,
                    eco_format!("{probe}: the sample has no source `{}`", probe.path),
                );
                continue;
            };
            let Some(edited) = probe.apply(&text) else {
                report.fail(
                    Check::Incremental,
                    at,
                    eco_format!("{probe}: `{}` does not hold `{}`", probe.path, probe.find),
                );
                continue;
            };
            if let Err(error) = host.set_source(&probe.path, &edited) {
                report.fail(Check::Incremental, at, eco_format!("{probe}: {error}"));
                continue;
            }
            let built = compile_each(host, &keys);
            let after = eco_format!("after {probe}, ");
            check_builds(&built, sample, Check::Incremental, &after, report);
            let calls = observed.take();
            answers.check(&calls, at, report);
            let keyed = calls.iter().filter(|c| c.method.keyed()).count();
            // A drawing is memoised on what its generator reads (SPEC
            // §3.2): an edit to nothing it reads draws nothing again. The
            // suite's paint probe sets `color`, which a generator may
            // declare it reads.
            let drawn = calls
                .iter()
                .filter(|c| c.method == Method::Generate)
                .count();
            if probe.kind == ProbeKind::Unread && drawn > 0 && !self.reads_color() {
                report.fail(
                    Check::Incremental,
                    at,
                    eco_format!(
                        "{probe} changes nothing the component reads, but the generator drew \
                         again ({drawn}×)"
                    ),
                );
            }
            match probe.kind {
                ProbeKind::Unread if keyed > 0 => report.fail(
                    Check::Incremental,
                    at,
                    eco_format!(
                        "{probe} changes nothing the component reads, but {} ran again",
                        listed(&calls)
                    ),
                ),
                ProbeKind::Read if keyed == 0 => report.fail(
                    Check::Incremental,
                    at,
                    eco_format!(
                        "{probe} changes a field the component reads, but none of its lints, \
                         aggregates or computed fields ran again"
                    ),
                ),
                _ => check_calls(&calls, &before, &probe.to_string(), at, report),
            }
            before.extend(calls);

            // The revert: the views are those of the first builds, so
            // nothing runs again, and the builds are the first ones.
            if let Err(error) = host.set_source(&probe.path, &text) {
                report.fail(Check::Incremental, at, eco_format!("{probe}: {error}"));
                for skipped in &probes[i + 1..] {
                    report.fail(
                        Check::Incremental,
                        at,
                        eco_format!("{skipped} was not made, as the edit before it stayed"),
                    );
                }
                return fresh;
            }
            let reverted = compile_each(host, &keys);
            let what = eco_format!("built again after {probe} and its revert");
            compare(&fresh, &reverted, &what, at, report);
            let calls = observed.take();
            answers.check(&calls, at, report);
            check_calls(&calls, &before, &what, at, report);
            before.extend(calls);
        }
        fresh
    }

    /// Whether a generator of the component declares it reads `color`,
    /// which the suite's paint probe sets.
    fn reads_color(&self) -> bool {
        (self.make)()
            .declarations()
            .generators
            .iter()
            .any(|g| g.reads.iter().any(|r| r.name.as_str() == "color"))
    }

    /// The probes of a sample: the two every sample gets, text after the
    /// entry file's content and a paint property on each of the
    /// component's elements, and the sample's own.
    fn probes(&self, host: &dyn Host, sample: &Sample) -> Vec<Probe> {
        let mut probes = Vec::new();
        if let Some(entry) = host.entry() {
            probes.push(Probe::append(
                entry,
                "\n\nA paragraph the conformance suite adds.\n",
            ));
        }
        if let Some(stylesheet) = host.stylesheet() {
            let component = (self.make)();
            let namespace = component.manifest().namespace();
            let mut rules = EcoString::from("\n");
            for element in component.declarations().elements {
                let _ = writeln!(
                    rules,
                    "{namespace}.{} {{ color: #102030; }}",
                    element.name.as_str()
                );
            }
            probes.push(Probe::append(stylesheet, rules));
        }
        probes.extend(sample.probes.iter().cloned());
        probes
    }

    /// Totality: some sample builds for every target, and every element
    /// the component declares appears in a view of some build.
    fn check_coverage(
        &self,
        seen: &BTreeSet<Name>,
        targets: &BTreeSet<Target>,
        report: &mut Report,
    ) {
        for target in Target::ALL.iter().filter(|t| !targets.contains(t)) {
            report.fail(
                Check::Totality,
                None,
                eco_format!("no sample builds for {}", target.as_str()),
            );
        }
        for element in (self.make)().declarations().elements {
            if !seen.contains(&element.name) {
                report.fail(
                    Check::Totality,
                    None,
                    eco_format!(
                        "no sample shows `{}` in any build, so its fallbacks are not checked",
                        element.name.as_str()
                    ),
                );
            }
        }
    }

    /// Determinism across processes: the test binary runs this test again
    /// as a child with another number of threads, another time zone and
    /// another locale, and the child's builds must be byte for byte those
    /// of this process.
    fn check_threads(&self, run: usize, fresh: &[Builds], report: &mut Report) {
        let child = match spawn_child(run) {
            Ok(child) => child,
            Err(error) => {
                report.fail(Check::Determinism, None, error);
                return;
            }
        };
        for (i, (sample, builds)) in self.samples.iter().zip(fresh).enumerate() {
            let at = Some(&sample.name);
            for (j, ((variant, target), built)) in builds.iter().enumerate() {
                let Ok(built) = built else { continue };
                let file = file_name(i, j);
                let output = std::fs::read(child.dir.join(format!("{file}.out"))).ok();
                let diagnostics = std::fs::read_to_string(child.dir.join(format!("{file}.diag")));
                let diagnostics = diagnostics.ok();
                let build = describe(variant.as_ref(), *target);
                if diagnostics.is_none() {
                    report.fail(
                        Check::Determinism,
                        at,
                        eco_format!("the child process did not build {build}"),
                    );
                    continue;
                }
                if output != built.output {
                    report.fail(
                        Check::Determinism,
                        at,
                        eco_format!(
                            "{build} writes other bytes with other threads, time zone and \
                             locale"
                        ),
                    );
                }
                if diagnostics.as_deref() != Some(&*render(&built.diagnostics)) {
                    report.fail(
                        Check::Determinism,
                        at,
                        eco_format!(
                            "{build} reports other diagnostics with other threads, time zone \
                             and locale"
                        ),
                    );
                }
            }
        }
    }

    /// The child's part: each sample built on a fresh world, written to
    /// `dir`.
    fn write_builds(&self, host: &mut dyn Host, dir: &Path, report: &mut Report) {
        for (i, sample) in self.samples.iter().enumerate() {
            if host.load(self.observed(), sample).is_err() {
                continue;
            }
            let keys = host.builds();
            for (j, (_, built)) in compile_each(host, &keys).into_iter().enumerate() {
                let Ok(built) = built else { continue };
                let file = file_name(i, j);
                let output = match &built.output {
                    Some(bytes) => std::fs::write(dir.join(format!("{file}.out")), bytes),
                    None => Ok(()),
                };
                let diagnostics = render(&built.diagnostics);
                let written = output
                    .and_then(|()| std::fs::write(dir.join(format!("{file}.diag")), &*diagnostics));
                if let Err(error) = written {
                    report.fail(
                        Check::Determinism,
                        Some(&sample.name),
                        eco_format!("the child process could not write its builds: {error}"),
                    );
                }
            }
        }
    }
}

/// A sample document: a project the suite builds with the component.
#[derive(Debug, Clone)]
#[non_exhaustive]
pub struct Sample {
    /// The sample's name, which failures name.
    pub name: EcoString,
    /// The text of the project's manifest.
    pub manifest: EcoString,
    /// The project's sources, by path, in the order they are set.
    pub files: Vec<(EcoString, EcoString)>,
    /// Edits whose effect on the component's calls the suite checks, past
    /// the two every sample gets.
    pub probes: Vec<Probe>,
    /// The codes of errors a build of the sample may report.
    pub allowed: Vec<EcoString>,
}

impl Sample {
    /// A sample with a manifest and no sources yet.
    pub fn new(name: impl Into<EcoString>, manifest: impl Into<EcoString>) -> Self {
        Self {
            name: name.into(),
            manifest: manifest.into(),
            files: Vec::new(),
            probes: Vec::new(),
            allowed: Vec::new(),
        }
    }

    /// The sample, with a source.
    pub fn file(mut self, path: impl Into<EcoString>, text: impl Into<EcoString>) -> Self {
        self.files.push((path.into(), text.into()));
        self
    }

    /// The sample, with a probe.
    pub fn probe(mut self, probe: Probe) -> Self {
        self.probes.push(probe);
        self
    }

    /// The sample, whose builds may report errors with this code.
    pub fn allow(mut self, code: impl Into<EcoString>) -> Self {
        self.allowed.push(code.into());
        self
    }
}

/// An edit to a sample's source, which replaces the first occurrence of
/// some text, and what it should do to the component's calls.
#[derive(Debug, Clone, Eq, PartialEq, Hash)]
#[non_exhaustive]
pub struct Probe {
    /// The source it edits.
    pub path: EcoString,
    /// The text it replaces; empty to append to the source.
    pub find: EcoString,
    /// The text it puts in its place.
    pub replace: EcoString,
    /// What it should do to the component's calls.
    pub kind: ProbeKind,
}

impl Probe {
    /// An edit that changes nothing the component reads, such as a field
    /// none of its lints, aggregates or computed fields declares it reads,
    /// set through a binding outside the instance's markup: it runs none
    /// of them again. (An edit inside an instance's own markup gives the
    /// instance a new location, which its view holds.)
    pub fn unread(
        path: impl Into<EcoString>,
        find: impl Into<EcoString>,
        replace: impl Into<EcoString>,
    ) -> Self {
        Self {
            path: path.into(),
            find: find.into(),
            replace: replace.into(),
            kind: ProbeKind::Unread,
        }
    }

    /// An edit that changes a field the component's lints, aggregates or
    /// computed fields read: at least one of them runs again, and none
    /// with a view it ran with before.
    pub fn read(
        path: impl Into<EcoString>,
        find: impl Into<EcoString>,
        replace: impl Into<EcoString>,
    ) -> Self {
        Self {
            kind: ProbeKind::Read,
            ..Self::unread(path, find, replace)
        }
    }

    /// Text appended to a source, which changes nothing the component
    /// reads.
    fn append(path: impl Into<EcoString>, text: impl Into<EcoString>) -> Self {
        Self::unread(path, "", text)
    }

    /// The source with the edit made, or `None` when it does not hold the
    /// text the edit replaces.
    fn apply(&self, text: &str) -> Option<String> {
        if self.find.is_empty() {
            return Some(format!("{text}{}", self.replace));
        }
        let at = text.find(self.find.as_str())?;
        let mut out = String::with_capacity(text.len() + self.replace.len());
        out.push_str(&text[..at]);
        out.push_str(&self.replace);
        out.push_str(&text[at + self.find.len()..]);
        Some(out)
    }
}

impl Display for Probe {
    fn fmt(&self, f: &mut Formatter<'_>) -> fmt::Result {
        if self.find.is_empty() {
            write!(
                f,
                "the edit that appends {:?} to `{}`",
                self.replace, self.path
            )
        } else {
            write!(
                f,
                "the edit of `{}` from {:?} to {:?}",
                self.path, self.find, self.replace
            )
        }
    }
}

/// What a [`Probe`] should do to the component's calls.
#[derive(Debug, Copy, Clone, Eq, PartialEq, Hash)]
#[non_exhaustive]
pub enum ProbeKind {
    /// It changes nothing the component reads.
    Unread,
    /// It changes a field the component reads.
    Read,
}

/// The compiler the suite builds samples with.
///
/// The suite loads each sample into a fresh world more than once, then
/// compiles and edits it through these calls. Panics in [`Host::compile`]
/// and [`Host::compile_parallel`] are failures of the build.
pub trait Host {
    /// Loads a sample into a fresh world whose only component is
    /// `component`, replacing the world loaded before.
    fn load(&mut self, component: Observed, sample: &Sample) -> Result<(), String>;

    /// The builds the loaded sample declares: each variant (`None` for a
    /// project without variants) on each of its targets.
    fn builds(&self) -> Vec<(Option<Name>, Target)>;

    /// The path of the loaded sample's entry file, if the suite may append
    /// text to it.
    fn entry(&self) -> Option<EcoString>;

    /// The path of a stylesheet of the loaded sample that applies to every
    /// build, if the suite may append rules to it.
    fn stylesheet(&self) -> Option<EcoString>;

    /// The text of one of the loaded sample's sources.
    fn source(&self, path: &str) -> Option<EcoString>;

    /// Sets the text of one of the loaded sample's sources.
    fn set_source(&mut self, path: &str, text: &str) -> Result<(), String>;

    /// Compiles one build of the loaded sample: a variant on a target.
    fn compile(&mut self, variant: Option<&Name>, target: Target) -> Built;

    /// Compiles builds of the loaded sample in parallel, on handles of one
    /// world, in the order given.
    fn compile_parallel(&mut self, builds: &[(Option<Name>, Target)]) -> Vec<Built>;
}

/// What a build gave: its output and its diagnostics.
#[derive(Debug, Clone, Eq, PartialEq, Hash)]
#[non_exhaustive]
pub struct Built {
    /// The file it writes, if any.
    pub output: Option<Vec<u8>>,
    /// Every diagnostic, in the order reported.
    pub diagnostics: Vec<Reported>,
}

impl Built {
    /// A build's output and diagnostics.
    pub fn new(output: Option<Vec<u8>>, diagnostics: Vec<Reported>) -> Self {
        Self {
            output,
            diagnostics,
        }
    }
}

/// A diagnostic a build reported, as the suite compares them.
#[derive(Debug, Clone, Eq, PartialEq, Hash)]
#[non_exhaustive]
pub struct Reported {
    /// Whether it is an error.
    pub error: bool,
    /// Its code, if it has one.
    pub code: Option<EcoString>,
    /// Its message.
    pub message: EcoString,
}

impl Reported {
    /// A diagnostic.
    pub fn new(error: bool, code: Option<EcoString>, message: impl Into<EcoString>) -> Self {
        Self {
            error,
            code,
            message: message.into(),
        }
    }
}

impl Display for Reported {
    fn fmt(&self, f: &mut Formatter<'_>) -> fmt::Result {
        f.write_str(if self.error { "error" } else { "warning" })?;
        if let Some(code) = &self.code {
            write!(f, "[{code}]")?;
        }
        write!(f, ": {}", self.message)
    }
}

/// The suite's checks, which [`Failure`]s name.
#[derive(Debug, Copy, Clone, Eq, PartialEq, Ord, PartialOrd, Hash)]
#[non_exhaustive]
pub enum Check {
    /// The manifest and declarations are deterministic and register.
    Declarations,
    /// Builds and calls give the same results however they run.
    Determinism,
    /// Every element builds on every target.
    Totality,
    /// Calls run again only when what they read changes.
    Incremental,
    /// Layout containers keep the contract of the interface.
    Containers,
    /// Runtime behaviours replay an event log alike and keep to their
    /// signatures.
    Replay,
    /// Each insert-menu entry, inserted into a sample, builds.
    Affordances,
    /// Maths functions answer alike, without a panic, with nodes the core
    /// can hold.
    Maths,
}

impl Display for Check {
    fn fmt(&self, f: &mut Formatter<'_>) -> fmt::Result {
        f.write_str(match self {
            Self::Declarations => "declarations",
            Self::Determinism => "determinism",
            Self::Totality => "totality",
            Self::Incremental => "incremental",
            Self::Containers => "containers",
            Self::Replay => "replay",
            Self::Affordances => "affordances",
            Self::Maths => "maths",
        })
    }
}

/// A check that failed.
#[derive(Debug, Clone, Eq, PartialEq, Hash)]
#[non_exhaustive]
pub struct Failure {
    /// The check.
    pub check: Check,
    /// The sample it failed on, if any one.
    pub sample: Option<EcoString>,
    /// What went wrong.
    pub message: EcoString,
}

impl Display for Failure {
    fn fmt(&self, f: &mut Formatter<'_>) -> fmt::Result {
        write!(f, "{}", self.check)?;
        if let Some(sample) = &self.sample {
            write!(f, " ({sample})")?;
        }
        write!(f, ": {}", self.message)
    }
}

/// What a run of the suite found.
#[derive(Debug, Clone, Default, Eq, PartialEq, Hash)]
pub struct Report {
    /// Every failure, in the order found.
    pub failures: Vec<Failure>,
}

impl Report {
    /// Whether every check passed.
    pub fn passed(&self) -> bool {
        self.failures.is_empty()
    }

    /// The failures of one check.
    pub fn of(&self, check: Check) -> impl Iterator<Item = &Failure> {
        self.failures.iter().filter(move |f| f.check == check)
    }

    /// Panics, listing every failure, unless every check passed.
    #[track_caller]
    pub fn assert_passed(&self) {
        if !self.passed() {
            let list: Vec<String> = self.failures.iter().map(|f| format!("- {f}")).collect();
            panic!(
                "the component fails the conformance suite:\n{}",
                list.join("\n")
            );
        }
    }

    fn fail(&mut self, check: Check, sample: Option<&EcoString>, message: impl Into<EcoString>) {
        let failure = Failure {
            check,
            sample: sample.cloned(),
            message: message.into(),
        };
        if !self.failures.contains(&failure) {
            self.failures.push(failure);
        }
    }
}

/// The layout-container check alone ([`Check::Containers`]): the containers
/// `component` declares, each checked with the trigger values its opening
/// property's type gives, without a host or samples.
pub fn check_containers(component: &dyn Component) -> Report {
    check_containers_with(component, &HashMap::new())
}

/// [`check_containers`], with the trigger values `triggers` gives by
/// container name, as [`Suite::trigger`] gives them.
pub fn check_containers_with(
    component: &dyn Component,
    triggers: &HashMap<EcoString, Vec<Value>>,
) -> Report {
    let mut report = Report::default();
    containers::check(component, triggers, &mut report);
    report
}

/// The replay check alone ([`Check::Replay`]): the runtime behaviours of
/// the components `make` makes, on the given instances and one per dynamic
/// element with its fields at their defaults, without a host or samples.
pub fn check_replay(make: impl Fn() -> Arc<dyn Component>, instances: &[Instance]) -> Report {
    let mut report = Report::default();
    replay::check(&make, instances, &mut report);
    report
}

/// The maths check alone ([`Check::Maths`]): the maths functions of the
/// components `make` makes, called with `calls` (function names and
/// arguments) and with arguments made from their parameters' kinds,
/// without a host or samples.
pub fn check_maths(
    make: impl Fn() -> Arc<dyn Component>,
    calls: &[(EcoString, crate::MathArgs)],
) -> Report {
    let mut report = Report::default();
    maths::check(&make, calls, &mut report);
    report
}

/// A component wrapped to record the calls the compiler makes to it,
/// which a [`Host`] registers in place of the component.
#[derive(Clone)]
pub struct Observed {
    inner: Arc<dyn Component>,
    log: Arc<Mutex<Vec<Call>>>,
}

impl Debug for Observed {
    fn fmt(&self, f: &mut Formatter<'_>) -> fmt::Result {
        f.debug_struct("Observed")
            .field("component", &self.inner.manifest().name)
            .finish_non_exhaustive()
    }
}

impl Observed {
    /// The component, wrapped.
    pub fn new(inner: Arc<dyn Component>) -> Self {
        Self {
            inner,
            log: Arc::default(),
        }
    }

    /// The calls recorded since the last time they were taken.
    fn take(&self) -> Vec<Call> {
        std::mem::take(&mut *self.log.lock().unwrap_or_else(PoisonError::into_inner))
    }

    fn record(
        &self,
        method: Method,
        key: EcoString,
        input: u64,
        answer: Option<u64>,
        instances: &mut dyn Iterator<Item = &Instance>,
    ) {
        let elements = instances.map(|i| i.name.name.clone()).collect();
        let call = Call {
            method,
            key,
            input,
            answer,
            elements,
        };
        self.log
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .push(call);
    }
}

impl Component for Observed {
    fn manifest(&self) -> ComponentManifest {
        self.inner.manifest()
    }

    fn declarations(&self) -> Declarations {
        self.inner.declarations()
    }

    fn lint(&self, view: &InstanceTree) -> EcoVec<LintDiagnostic> {
        let out = self.inner.lint(view);
        let answer = Some(hash(&out));
        self.record(
            Method::Lint,
            "".into(),
            hash(view),
            answer,
            &mut view.iter(),
        );
        out
    }

    fn aggregate(&self, name: &str, view: &InstanceTree) -> Option<Value> {
        let out = self.inner.aggregate(name, view);
        let answer = Some(hash(&out));
        self.record(
            Method::Aggregate,
            name.into(),
            hash(view),
            answer,
            &mut view.iter(),
        );
        out
    }

    fn compute(&self, element: &str, field: &str, instance: &Instance) -> Option<Value> {
        let out = self.inner.compute(element, field, instance);
        let key = eco_format!("{element}.{field}");
        let answer = Some(hash(&out));
        self.record(
            Method::Compute,
            key,
            hash(instance),
            answer,
            &mut walk(instance),
        );
        out
    }

    fn export(
        &self,
        element: &str,
        target: Target,
        instance: &Instance,
    ) -> Option<EcoVec<ExportBlock>> {
        let out = self.inner.export(element, target, instance);
        let key = eco_format!("{element} {}", target.as_str());
        let answer = Some(hash(&out));
        self.record(
            Method::Export,
            key,
            hash(instance),
            answer,
            &mut walk(instance),
        );
        out
    }

    fn layout_container(&self, name: &str) -> Option<&dyn LayoutContainer> {
        self.inner.layout_container(name)
    }

    fn furniture(&self, name: &str, page: &PageView) -> Option<EcoString> {
        let out = self.inner.furniture(name, page);
        let answer = Some(hash(&out));
        self.record(
            Method::Furniture,
            name.into(),
            hash(page),
            answer,
            &mut [].iter(),
        );
        out
    }

    fn generate(
        &self,
        element: &str,
        instance: &Instance,
        cx: &mut dyn GraphicCx,
    ) -> Option<Graphic> {
        let out = self.inner.generate(element, instance, cx);
        // A drawing holds floats, so it has no hash, and what it samples
        // through `cx` is not part of the instance: the call is recorded
        // for the elements it shows, not compared.
        self.record(
            Method::Generate,
            element.into(),
            hash(instance),
            None,
            &mut walk(instance),
        );
        out
    }

    fn runtime(&self, element: &str) -> Option<&dyn RuntimeBehaviour> {
        self.inner.runtime(element)
    }

    fn import(&self, format: &str, bytes: &[u8]) -> Option<Result<Value, crate::ImportError>> {
        self.inner.import(format, bytes)
    }

    fn math(
        &self,
        name: &str,
        args: &crate::MathArgs,
    ) -> Option<Result<crate::MathOutput, crate::MathError>> {
        self.inner.math(name, args)
    }

    fn math_in(
        &self,
        name: &str,
        args: &crate::MathArgs,
        cx: &crate::ComponentsCx,
    ) -> Option<Result<crate::MathOutput, crate::MathError>> {
        self.inner.math_in(name, args, cx)
    }

    fn check_components(&self, cx: &crate::ComponentsCx) -> EcoVec<crate::ComponentIssue> {
        self.inner.check_components(cx)
    }
}

/// A call the compiler made to an [`Observed`] component.
#[derive(Debug, Clone)]
struct Call {
    method: Method,
    /// What the call names past its input: the aggregate, the element
    /// and field, the furniture function.
    key: EcoString,
    /// The hash of its input: the view, the instance, the page.
    input: u64,
    /// The hash of its answer, where answers are compared.
    answer: Option<u64>,
    /// The names of the elements in its input.
    elements: Vec<Name>,
}

/// The extension-point calls the suite records.
#[derive(Debug, Copy, Clone, Eq, PartialEq, Ord, PartialOrd, Hash)]
enum Method {
    Lint,
    Aggregate,
    Compute,
    Export,
    Furniture,
    Generate,
}

impl Method {
    /// Whether the core memoises the call by its view (SPEC §3.2), so it
    /// runs at most once per view on a world.
    fn keyed(self) -> bool {
        matches!(self, Self::Lint | Self::Aggregate | Self::Compute)
    }

    fn describe(self) -> &'static str {
        match self {
            Self::Lint => "the lints",
            Self::Aggregate => "the aggregate",
            Self::Compute => "the computed field",
            Self::Export => "the export",
            Self::Furniture => "the furniture",
            Self::Generate => "the generator",
        }
    }
}

/// The answers of every call so far, by call and input: a call answered
/// twice with the same input must give the same answer.
#[derive(Default)]
struct Answers(HashMap<(Method, EcoString, u64), u64>);

impl Answers {
    fn check(&mut self, calls: &[Call], at: Option<&EcoString>, report: &mut Report) {
        for call in calls {
            let Some(answer) = call.answer else { continue };
            let key = (call.method, call.key.clone(), call.input);
            if *self.0.entry(key).or_insert(answer) != answer {
                report.fail(
                    Check::Determinism,
                    at,
                    eco_format!(
                        "{} `{}` answered the same input differently",
                        call.method.describe(),
                        call.key
                    ),
                );
            }
        }
    }
}

/// Fails each build of `builds` that panicked, wrote no file where its
/// target writes one, or reported an error the sample does not allow.
fn check_builds(builds: &Builds, sample: &Sample, check: Check, prefix: &str, report: &mut Report) {
    let at = Some(&sample.name);
    for ((variant, target), built) in builds {
        let build = describe(variant.as_ref(), *target);
        match built {
            Err(panic) => report.fail(check, at, eco_format!("{prefix}{build} panicked: {panic}")),
            Ok(built) => {
                if target.extension().is_some() && built.output.is_none() {
                    report.fail(check, at, eco_format!("{prefix}{build} wrote no file"));
                }
                for d in built.diagnostics.iter().filter(|d| d.error) {
                    if !d.code.as_ref().is_some_and(|c| sample.allowed.contains(c)) {
                        report.fail(check, at, eco_format!("{prefix}{build}: {d}"));
                    }
                }
            }
        }
    }
}

/// Fails each keyed call among `calls` that runs with an input it already
/// ran with, among `calls` or `before`, on the same world.
fn check_calls(
    calls: &[Call],
    before: &[Call],
    what: &str,
    at: Option<&EcoString>,
    report: &mut Report,
) {
    let mut ran: BTreeSet<(Method, &str, u64)> = before
        .iter()
        .filter(|c| c.method.keyed())
        .map(|c| (c.method, c.key.as_str(), c.input))
        .collect();
    for call in calls.iter().filter(|c| c.method.keyed()) {
        if !ran.insert((call.method, call.key.as_str(), call.input)) {
            let key = if call.key.is_empty() {
                EcoString::new()
            } else {
                eco_format!(" `{}`", call.key)
            };
            report.fail(
                Check::Incremental,
                at,
                eco_format!(
                    "{}{key} ran again in {what} with a view it had run with",
                    call.method.describe()
                ),
            );
        }
    }
}

/// The keyed calls among `calls`, listed for a message.
fn listed(calls: &[Call]) -> String {
    let mut counts: BTreeMap<(Method, &str), usize> = BTreeMap::new();
    for call in calls.iter().filter(|c| c.method.keyed()) {
        *counts.entry((call.method, call.key.as_str())).or_default() += 1;
    }
    let list: Vec<String> = counts
        .into_iter()
        .map(|((method, key), n)| {
            let key = if key.is_empty() {
                String::new()
            } else {
                format!(" `{key}`")
            };
            format!("{}{key} ({n}×)", method.describe())
        })
        .collect();
    list.join(", ")
}

/// A sample's builds: each variant on each of its targets, in order.
type Keys = Vec<(Option<Name>, Target)>;

/// What each build gave, or the message of its panic.
type Builds = Vec<((Option<Name>, Target), Result<Built, String>)>;

/// Compiles each build, one at a time, catching panics.
fn compile_each(host: &mut dyn Host, keys: &Keys) -> Builds {
    keys.iter()
        .map(|(variant, target)| {
            let built = catch_unwind(AssertUnwindSafe(|| host.compile(variant.as_ref(), *target)))
                .map_err(|panic| panic_message(&*panic));
            ((variant.clone(), *target), built)
        })
        .collect()
}

/// Fails each build of `other` whose output or diagnostics differ from the
/// same build's in `first`.
fn compare(first: &Builds, other: &Builds, how: &str, at: Option<&EcoString>, report: &mut Report) {
    for ((key, a), (_, b)) in first.iter().zip(other) {
        let (Ok(a), Ok(b)) = (a, b) else { continue };
        let build = describe(key.0.as_ref(), key.1);
        if a.output != b.output {
            report.fail(
                Check::Determinism,
                at,
                eco_format!("{build} writes other bytes when {how}"),
            );
        }
        if a.diagnostics != b.diagnostics {
            report.fail(
                Check::Determinism,
                at,
                eco_format!(
                    "{build} reports other diagnostics when {how}:\n{}\nand\n{}",
                    render(&a.diagnostics),
                    render(&b.diagnostics)
                ),
            );
        }
    }
}

/// A build as messages name it: `the build of exam for docx`.
fn describe(variant: Option<&Name>, target: Target) -> EcoString {
    match variant {
        Some(variant) => eco_format!("the build of {} for {}", variant.as_str(), target.as_str()),
        None => eco_format!("the build for {}", target.as_str()),
    }
}

/// Diagnostics, one a line.
fn render(diagnostics: &[Reported]) -> EcoString {
    let mut out = EcoString::new();
    for d in diagnostics {
        let _ = writeln!(out, "{d}");
    }
    out
}

/// An instance and every instance in its parts, in document order.
fn walk(instance: &Instance) -> impl Iterator<Item = &Instance> {
    let mut stack = vec![instance];
    std::iter::from_fn(move || {
        let next = stack.pop()?;
        for part in next.parts.iter().rev() {
            stack.extend(part.children.iter().rev());
        }
        Some(next)
    })
}

fn hash(value: &impl Hash) -> u64 {
    let mut hasher = DefaultHasher::new();
    value.hash(&mut hasher);
    hasher.finish()
}

fn panic_message(panic: &(dyn std::any::Any + Send)) -> String {
    panic
        .downcast_ref::<&str>()
        .map(|s| s.to_string())
        .or_else(|| panic.downcast_ref::<String>().cloned())
        .unwrap_or_else(|| "a panic without a message".into())
}

/// The name of the files a child process writes the `build`th build of
/// the `sample`th sample to, less their extensions: `.out` for the output,
/// `.diag` for the diagnostics.
fn file_name(sample: usize, build: usize) -> String {
    format!("sample-{sample}-build-{build}")
}

/// A child process that has built the samples, and the directory its
/// builds are in, removed when it is dropped.
struct Child {
    dir: PathBuf,
}

impl Drop for Child {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.dir);
    }
}

/// Runs the current test again in a child process of the test binary, to
/// build for the `run`th run of a suite in it, with another number of
/// threads (one, or seven where this process has one), another time zone
/// and another locale, and waits for it.
fn spawn_child(run: usize) -> Result<Child, EcoString> {
    let test = std::thread::current()
        .name()
        .filter(|name| *name != "main")
        .map(str::to_owned)
        .ok_or("the suite runs outside a test thread, so it cannot run its test as a child")?;
    let exe = std::env::current_exe()
        .map_err(|error| eco_format!("the test binary cannot be found: {error}"))?;
    let ours = std::env::var("RAYON_NUM_THREADS")
        .ok()
        .and_then(|n| n.parse::<usize>().ok())
        .filter(|n| *n > 0)
        .or_else(|| std::thread::available_parallelism().ok().map(Into::into));
    let threads = if ours == Some(1) { "7" } else { "1" };
    // A name no one can foresee, from the random keys of a `RandomState`,
    // made new so that a directory someone else made is never used.
    let unique = RandomState::new().hash_one((std::process::id(), &test, run));
    let dir = std::env::temp_dir().join(format!("folio-conformance-{unique:016x}"));
    std::fs::create_dir(&dir)
        .map_err(|error| eco_format!("the child's directory cannot be made: {error}"))?;
    let child = Child { dir };
    let output = std::process::Command::new(exe)
        .args([test.as_str(), "--exact", "--nocapture", "--test-threads=1"])
        .env(CHILD_ENV, &child.dir)
        .env(RUN_ENV, run.to_string())
        .env("RAYON_NUM_THREADS", threads)
        .env("TZ", "Pacific/Chatham")
        .env("LC_ALL", "pl_PL.UTF-8")
        .env("LANG", "pl_PL.UTF-8")
        .output()
        .map_err(|error| eco_format!("the child process cannot start: {error}"))?;
    if !output.status.success() {
        return Err(eco_format!(
            "the child process failed:\n{}{}",
            String::from_utf8_lossy(&output.stdout),
            String::from_utf8_lossy(&output.stderr)
        ));
    }
    Ok(child)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn probes_replace_the_first_occurrence_or_append() {
        let probe = Probe::unread("a", "x", "yy");
        assert_eq!(probe.apply("axbx").as_deref(), Some("ayybx"));
        assert_eq!(probe.apply("ab"), None);
        assert_eq!(Probe::append("a", "!").apply("ab").as_deref(), Some("ab!"));
    }

    #[test]
    fn file_names_differ_for_every_build() {
        assert_eq!(file_name(1, 12), "sample-1-build-12");
        assert_ne!(file_name(11, 2), file_name(1, 12));
    }
}
