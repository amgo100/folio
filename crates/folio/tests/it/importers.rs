//! Asset importers (SPEC §3.2, #125): a component reads a data format of
//! its own, which `read(path, format: ..)` names, and the data drives a
//! plot's series; the importer is pure, and an edit of its file evaluates
//! and draws again only what read it.

use std::sync::Arc;
use std::sync::atomic::{AtomicUsize, Ordering};

use folio::{Event, Target, World};
use folio_component::{
    Component, ComponentManifest, ComponentName, Declarations, ImportError, ImporterDecl, Name,
    Scalar, Value,
};

/// A data logger's format: a reading per line, `time position`, numbers
/// separated by spaces, and comments after `#`.
struct Logger {
    /// How many files it has read.
    calls: Arc<AtomicUsize>,
}

impl Component for Logger {
    fn manifest(&self) -> ComponentManifest {
        ComponentManifest::new(
            ComponentName::new("logger").unwrap(),
            semver::Version::new(0, 0, 0),
            [Target::Pdf],
        )
    }

    fn declarations(&self) -> Declarations {
        let mut out = Declarations::new();
        out.importers = ecow::EcoVec::from([
            ImporterDecl::new(Name::new("dlog").unwrap()).with_extensions(["dlog".into()]),
            ImporterDecl::new(Name::new("deep").unwrap()),
            ImporterDecl::new(Name::new("twice").unwrap()),
        ]);
        out
    }

    fn import(&self, format: &str, bytes: &[u8]) -> Option<Result<Value, ImportError>> {
        match format {
            // Arrays in arrays, far deeper than a script's values nest.
            "deep" => {
                let mut value = Value::None;
                for _ in 0..100_000 {
                    value = Value::Array(ecow::EcoVec::from([value]));
                }
                return Some(Ok(value));
            }
            "twice" => {
                let one = Value::Int(1);
                let key = Name::new("t").unwrap();
                return Some(Ok(Value::Dict(ecow::EcoVec::from([
                    (key.clone(), one.clone()),
                    (key, one),
                ]))));
            }
            "dlog" => {}
            _ => return None,
        }
        self.calls.fetch_add(1, Ordering::SeqCst);
        let Ok(text) = std::str::from_utf8(bytes) else {
            return Some(Err(ImportError::new("the file is not text")));
        };
        let mut rows = ecow::EcoVec::new();
        let mut at = 0;
        for line in text.split_inclusive('\n') {
            let start = at;
            at += line.len();
            let reading = line.split('#').next().unwrap_or("").trim();
            if reading.is_empty() {
                continue;
            }
            let numbers: Vec<Option<f64>> =
                reading.split_whitespace().map(|n| n.parse().ok()).collect();
            let [Some(t), Some(x)] = numbers[..] else {
                return Some(Err(ImportError::new(
                    "a reading is a time and a position, two numbers",
                )
                .at(start..start + line.trim_end().len())));
            };
            let number = |v: f64| Value::Number(Scalar::new(v));
            rows.push(Value::Dict(ecow::EcoVec::from([
                (Name::new("t").unwrap(), number(t)),
                (Name::new("x").unwrap(), number(x)),
            ])));
        }
        Some(Ok(Value::Array(rows)))
    }
}

const MANIFEST: &str = "[project]\nentry = \"main.fol\"\nedition = \"2027\"\ncompiler = \"0.0.0\"\n\
                        lang = \"en-GB\"\n\n[components]\nplot = {}\nlogger = { version = \"0.0.0\" }\n";

const RUN: &str = "# trolley on a ramp\n0.0 0.00\n0.5 0.12\n1.0 0.50\n1.5 1.13\n2.0 2.00\n";

/// A world with the logger component, whose query executions are counted.
fn world(main: &str) -> (World, Arc<AtomicUsize>, Arc<std::sync::Mutex<Vec<String>>>) {
    let calls = Arc::new(AtomicUsize::new(0));
    let queries = Arc::new(std::sync::Mutex::new(Vec::new()));
    let sink = queries.clone();
    let mut registry = folio::WorldBuilder::first_party();
    registry
        .register(Logger {
            calls: calls.clone(),
        })
        .unwrap();
    let mut world = World::builder()
        .components(registry)
        .on_event(move |event| {
            if let Event::Execute { query } = event {
                sink.lock().unwrap().push(query.to_string());
            }
        })
        .build(MANIFEST, None)
        .unwrap();
    world.set_source("main.fol", main).unwrap();
    world.set_file("run.dlog", RUN.as_bytes().to_vec()).unwrap();
    world
        .set_file("other.dlog", RUN.as_bytes().to_vec())
        .unwrap();
    (world, calls, queries)
}

fn messages(world: &World) -> Vec<String> {
    folio::check(world, Target::Pdf, None)
        .unwrap()
        .diagnostics
        .iter()
        .map(|d| d.message.to_string())
        .collect()
}

#[test]
fn a_components_format_drives_a_plot() {
    let main = "#let run = read(\"run.dlog\", format: \"dlog\")\n\n\
                Readings: #run.len(); the last at #run.last().t s.\n\n\
                #plot(x: (0, 2), y: (0, 2))[\n  #series(data: run, x: \"t\", y: \"x\")\n]\n";
    let (world, calls, _) = world(main);
    let compiled = folio::compile(&world, Target::Pdf, None).unwrap();
    assert!(compiled.output.is_some(), "{:?}", compiled.diagnostics);
    assert!(
        compiled.diagnostics.is_empty(),
        "{:?}",
        compiled.diagnostics
    );
    assert_eq!(calls.load(Ordering::SeqCst), 1);
    let pdf = compiled.output.as_ref().unwrap();
    let text: String = folio_pdf::extract_text(pdf)
        .unwrap()
        .pages
        .join(" ")
        .chars()
        .filter(|c| !c.is_whitespace())
        .collect();
    assert!(text.contains("Readings:5;thelastat2"), "{text}");

    // Qualified, or by the file's extension, it is the same format.
    for asked in ["\"logger.dlog\"", "auto"] {
        let main = main.replace("format: \"dlog\"", &format!("format: {asked}"));
        let (world, _, _) = self::world(&main);
        let found = messages(&world);
        assert!(found.is_empty(), "{asked}: {found:?}");
    }
}

#[test]
fn an_unknown_format_or_a_bad_file_is_an_error_at_the_call() {
    let (world, _, _) = world("#read(\"run.dlog\", format: \"datalog\")\n");
    let found = messages(&world);
    assert!(
        found.iter().any(|m| m.starts_with(
            "no component in use reads the format `datalog`; the components in use read"
        ) && m.contains("`logger.dlog`")),
        "{found:?}"
    );
    let (mut world, _, _) = self::world("#read(\"notes.txt\", format: auto)\n");
    world.set_file("notes.txt", b"plain".to_vec()).unwrap();
    let found = messages(&world);
    assert!(
        found
            .iter()
            .any(|m| m.starts_with("no component in use reads files ending in `.txt`")),
        "{found:?}"
    );

    // The importer's error, at the line it names in the file.
    let (mut world, _, _) = self::world("#read(\"run.dlog\", format: \"dlog\")\n");
    world
        .set_file("run.dlog", b"0.0 0.00\n0.5 oops\n".to_vec())
        .unwrap();
    let checked = folio::compile(&world, Target::Pdf, None).unwrap();
    let error = checked
        .diagnostics
        .iter()
        .find(|d| {
            d.message.starts_with(
                "cannot read `run.dlog` as `logger.dlog`: a reading is a time and a position",
            )
        })
        .unwrap_or_else(|| panic!("{:?}", checked.diagnostics));
    assert_eq!(error.related.len(), 1, "{error:?}");
    // With its line and column, as the core's readers say them.
    assert!(error.message.ends_with("(line 2, column 1)"), "{error:?}");

    // Data nested past the language's limit, or a dictionary with a key
    // twice, is an error at the call, not a crash.
    for (format, message) in [
        ("deep", "the data is nested more than 100 deep"),
        ("twice", "a dictionary holds the key `t` twice"),
    ] {
        let (world, _, _) = self::world(&format!("#read(\"run.dlog\", format: \"{format}\")\n"));
        let found = messages(&world);
        assert!(
            found.iter().any(|m| m.ends_with(message)),
            "{format}: {found:?}"
        );
    }
}

#[test]
fn the_registry_checks_importers() {
    struct Bad(Vec<ImporterDecl>);
    impl Component for Bad {
        fn manifest(&self) -> ComponentManifest {
            ComponentManifest::new(
                ComponentName::new("bad").unwrap(),
                semver::Version::new(0, 0, 0),
                [Target::Pdf],
            )
        }
        fn declarations(&self) -> Declarations {
            let mut out = Declarations::new();
            out.importers = self.0.iter().cloned().collect();
            out
        }
    }
    let name = |n: &str| Name::new(n).unwrap();
    for (decls, error) in [
        (
            vec![ImporterDecl::new(name("csv"))],
            "importer `csv` has the name of a format the core reads itself",
        ),
        (
            vec![ImporterDecl::new(name("a")), ImporterDecl::new(name("a"))],
            "importer `a` is declared twice",
        ),
        (
            vec![ImporterDecl::new(name("b")).with_extensions([".DLog".into()])],
            "importer `b` declares the extension `.DLog`",
        ),
        (
            vec![
                ImporterDecl::new(name("c")).with_extensions(["log".into()]),
                ImporterDecl::new(name("d")).with_extensions(["log".into()]),
            ],
            "importers `c` and `d` both read the extension `log`",
        ),
    ] {
        let mut registry = folio_component::Registry::new();
        let errors = registry.register(Bad(decls)).unwrap_err();
        assert!(
            errors.iter().any(|e| e.to_string().contains(error)),
            "{error}: {errors:?}"
        );
    }
}

#[test]
fn editing_a_file_draws_again_only_the_plot_that_read_it() {
    let main = "= Runs\n\n\
                #plot(x: (0, 2), y: (0, 2))[\n  \
                #series(data: read(\"run.dlog\", format: \"dlog\"), x: \"t\", y: \"x\")\n]\n\n\
                Between the plots.\n\n\
                #plot(x: (0, 2), y: (0, 2))[\n  \
                #series(data: read(\"other.dlog\", format: \"dlog\"), x: \"t\", y: \"x\")\n]\n";
    let (mut world, calls, queries) = world(main);
    let compiled = folio::compile(&world, Target::Pdf, None).unwrap();
    assert!(compiled.output.is_some(), "{:?}", compiled.diagnostics);
    assert_eq!(calls.load(Ordering::SeqCst), 2);
    let first = world.drawing_stats();

    // An edit of the text reads no file again and draws nothing again.
    let at = main.find("Between").unwrap();
    world.edit_source("main.fol", at..at + 7, "Among").unwrap();
    folio::compile(&world, Target::Pdf, None).unwrap();
    assert_eq!(calls.load(Ordering::SeqCst), 2);
    let second = world.drawing_stats();
    assert_eq!(second.misses, first.misses, "{first:?} {second:?}");

    // An edit of one file reads it again, and draws its plot alone again.
    queries.lock().unwrap().clear();
    world
        .set_file("run.dlog", RUN.replace("2.0 2.00", "2.0 1.90").into_bytes())
        .unwrap();
    let compiled = folio::compile(&world, Target::Pdf, None).unwrap();
    assert!(compiled.output.is_some(), "{:?}", compiled.diagnostics);
    assert_eq!(calls.load(Ordering::SeqCst), 3);
    let third = world.drawing_stats();
    assert_eq!(third.misses, second.misses + 1, "{second:?} {third:?}");
    let imported = queries
        .lock()
        .unwrap()
        .iter()
        .filter(|q| q.split('(').next() == Some("imported"))
        .count();
    assert_eq!(imported, 1, "{:?}", queries.lock().unwrap());
}
