//! The user guide's stylesheet and command-line pages (`docs/guide`) stay
//! true to the compiler: every example project under
//! `docs/guide/examples/stylesheets` and `docs/guide/examples/cli` builds
//! with the `folio` binary without errors or warnings, or, for the projects
//! that show a diagnostic, fails with that diagnostic; the property
//! reference lists every property of the registry and no other, each in its
//! group and inheriting as it does (its values, initial value and status at
//! present are written by hand and not checked); `cli.md` has a section for
//! each command and lists the options and arguments its `--help` prints;
//! and the outputs the guide quotes are those the commands give.

use std::collections::{BTreeMap, BTreeSet};
use std::fs;
use std::path::{Path, PathBuf};
use std::process::{Command, Output};

/// The guide's directory.
fn guide() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("../../docs/guide")
}

/// The example folders these pages own.
const EXAMPLE_DIRS: &[&str] = &["stylesheets", "cli"];

/// The example projects that show a diagnostic on purpose: the project,
/// relative to `docs/guide/examples`, and text the build's standard error
/// must hold. Their builds fail.
const SHOWS_ERROR: &[(&str, &str)] = &[
    (
        "stylesheets/unknown-property",
        "error: unknown property `colour`",
    ),
    (
        "stylesheets/strict-error",
        "error[strict-mode]: the layout hint `keep-with-next` of `figure`",
    ),
];

/// Runs `folio` in a directory with the running compiler, whatever version
/// the example pins.
fn folio(dir: &Path, args: &[&str]) -> Output {
    Command::new(env!("CARGO_BIN_EXE_folio"))
        .args(args)
        .args(["--compiler", "current"])
        .arg("--color")
        .arg("never")
        .current_dir(dir)
        .env_remove("FOLIO_CACHE_DIR")
        .output()
        .unwrap()
}

/// Runs `folio` with arguments alone, such as `build --help`.
fn folio_plain(args: &[&str]) -> String {
    let output = Command::new(env!("CARGO_BIN_EXE_folio"))
        .args(args)
        .output()
        .unwrap();
    assert!(output.status.success(), "folio {}", args.join(" "));
    String::from_utf8(output.stdout).unwrap()
}

fn stderr(output: &Output) -> String {
    String::from_utf8_lossy(&output.stderr).into_owned()
}

fn stdout(output: &Output) -> String {
    String::from_utf8_lossy(&output.stdout).into_owned()
}

/// Copies a directory and everything in it but the output folders a
/// reader who builds an example in place gets.
fn copy_dir(from: &Path, to: &Path) {
    fs::create_dir_all(to).unwrap();
    for entry in fs::read_dir(from).unwrap() {
        let entry = entry.unwrap();
        if entry.file_name() == "out" && entry.path().is_dir() {
            continue;
        }
        let target = to.join(entry.file_name());
        if entry.file_type().unwrap().is_dir() {
            copy_dir(&entry.path(), &target);
        } else {
            fs::copy(entry.path(), target).unwrap();
        }
    }
}

/// The example projects, as paths relative to `docs/guide/examples`: each
/// folder of the example folders that holds a `folio.toml`.
fn projects() -> Vec<String> {
    let examples = guide().join("examples");
    let mut out = Vec::new();
    for dir in EXAMPLE_DIRS {
        for entry in fs::read_dir(examples.join(dir)).unwrap() {
            let entry = entry.unwrap();
            if entry.path().join("folio.toml").is_file() {
                out.push(format!("{dir}/{}", entry.file_name().to_string_lossy()));
            }
        }
    }
    out.sort();
    out
}

/// A copy of an example project in a temporary directory, so that builds
/// write nothing into the repository.
fn copy_of(project: &str) -> tempfile::TempDir {
    let dir = tempfile::tempdir().unwrap();
    copy_dir(&guide().join("examples").join(project), dir.path());
    dir
}

/// The text of a guide page.
fn page(name: &str) -> String {
    fs::read_to_string(guide().join(name)).unwrap()
}

/// The first fenced block after `marker` in `text`, without its fences.
fn block_after(text: &str, marker: &str) -> String {
    let start = text.find(marker).unwrap_or_else(|| panic!("`{marker}`")) + marker.len();
    let rest = &text[start..];
    let open = rest.find("```").unwrap();
    let body = &rest[open..];
    let body = &body[body.find('\n').unwrap() + 1..];
    body[..body.find("```").unwrap()].to_owned()
}

#[test]
fn example_projects_build() {
    let projects = projects();
    assert!(projects.len() >= 2, "{projects:?}");
    for (project, _) in SHOWS_ERROR {
        assert!(
            projects.iter().any(|p| p == project),
            "{project} is not an example project"
        );
    }
    for project in &projects {
        let dir = copy_of(project);
        let output = folio(dir.path(), &["build"]);
        let text = stderr(&output);
        match SHOWS_ERROR.iter().find(|(p, _)| p == project) {
            Some((_, expected)) => {
                assert_eq!(output.status.code(), Some(1), "{project}:\n{text}");
                assert!(text.contains(expected), "{project}:\n{text}");
            }
            None => {
                assert!(output.status.success(), "{project}:\n{text}");
                assert!(
                    !text.contains("error") && !text.contains("warning"),
                    "{project} should build cleanly:\n{text}"
                );
                assert!(text.contains("wrote "), "{project}:\n{text}");
            }
        }
    }
}

/// Teachers copy the examples, so they are in the layout `folio fmt` gives.
#[test]
fn example_projects_are_formatted() {
    for project in projects() {
        let dir = copy_of(&project);
        let output = folio(dir.path(), &["fmt", "--check"]);
        assert!(output.status.success(), "{project}:\n{}", stderr(&output));
    }
}

#[test]
fn shuffled_versions_build_one_at_a_time() {
    let dir = copy_of("cli/shuffled");
    let output = folio(
        dir.path(),
        &["build", "--versions", "B", "--variant", "quiz"],
    );
    assert!(output.status.success(), "{}", stderr(&output));
    assert_eq!(stderr(&output), "wrote out/B/main-quiz.pdf\n");
}

/// The lessons of one project, as `cli.md` builds them.
#[test]
fn lessons_build_one_at_a_time() {
    let dir = copy_of("cli/lessons");
    let quoted = block_after(&page("cli.md"), "## Several documents in one project");
    let lines: Vec<_> = quoted.lines().collect();
    assert_eq!(lines.len(), 4, "{quoted}");
    for pair in lines.chunks(2) {
        let command = pair[0].strip_prefix("$ folio ").unwrap();
        let args: Vec<_> = command.split(' ').collect();
        let output = folio(dir.path(), &args);
        assert!(output.status.success(), "{}", stderr(&output));
        assert_eq!(stderr(&output), format!("{}\n", pair[1]));
    }
}

#[test]
fn worksheet_checks_and_queries() {
    let dir = copy_of("cli/worksheet");
    let output = folio(dir.path(), &["check", "--leaks"]);
    assert!(output.status.success(), "{}", stderr(&output));
    assert!(!dir.path().join("out").exists());
    let output = folio(dir.path(), &["query", "heading", "--variant", "answers"]);
    assert!(output.status.success(), "{}", stderr(&output));
    let document: serde_json::Value = serde_json::from_str(&stdout(&output)).unwrap();
    let elements = document["builds"][0]["elements"].as_array().unwrap();
    let texts: Vec<_> = elements
        .iter()
        .map(|e| e["text"].as_str().unwrap())
        .collect();
    assert_eq!(texts, ["Questions", "Answers"]);
    // The opening example of cli.md.
    let output = folio(dir.path(), &["build"]);
    assert!(output.status.success(), "{}", stderr(&output));
    let quoted = block_after(&page("cli.md"), "To build a worksheet");
    let wrote: String = quoted
        .lines()
        .filter(|l| l.starts_with("wrote "))
        .map(|l| format!("{l}\n"))
        .collect();
    assert_eq!(stderr(&output), wrote);
}

/// The overrides report and the promotion that `stylesheets.md` quotes.
#[test]
fn overrides_report_and_promotion_are_as_quoted() {
    let text = page("stylesheets.md");
    let dir = copy_of("stylesheets/overrides");
    let output = folio(dir.path(), &["check", "--report", "overrides"]);
    assert!(output.status.success(), "{}", stderr(&output));
    let quoted = block_after(&text, "lists every one, by file and line:");
    let quoted: String = quoted
        .lines()
        .filter(|l| !l.starts_with('$'))
        .map(|l| format!("{l}\n"))
        .collect();
    assert_eq!(stdout(&output), quoted);

    let output = folio(dir.path(), &["promote", "main.fol:9"]);
    assert!(output.status.success(), "{}", stderr(&output));
    let main = fs::read_to_string(dir.path().join("main.fol")).unwrap();
    let call = block_after(&text, "removes the hint and the override from the figure:");
    assert!(main.contains(&call), "{main}");
    let sheet = fs::read_to_string(dir.path().join("styles/overrides.fsty")).unwrap();
    let rules = block_after(&text, "adds rules at the end of the overrides sheet:");
    assert!(sheet.ends_with(&rules), "{sheet}");

    // A styled span has no element to carry a rule.
    let output = folio(dir.path(), &["promote", "main.fol:13:7"]);
    assert_eq!(output.status.code(), Some(1), "{}", stderr(&output));
}

/// The rows of the property reference: each property with its group (the
/// heading above its table) and whether it inherits.
fn documented_properties() -> BTreeMap<String, (String, bool)> {
    let mut out = BTreeMap::new();
    let mut group = None;
    for line in page("properties.md").lines() {
        if let Some(heading) = line.strip_prefix("## ") {
            group = Some(heading.to_lowercase());
            continue;
        }
        let Some(row) = line.strip_prefix("| `") else {
            continue;
        };
        let cells: Vec<&str> = row.split(" | ").collect();
        let name = cells[0].split('`').next().unwrap();
        if name.contains('*') {
            // `docx-*`, `pptx-*`: open-ended.
            continue;
        }
        let inherited = match cells[3] {
            "yes" => true,
            "no" => false,
            other => panic!("`{name}`: inherited `{other}`"),
        };
        let group = group
            .clone()
            .unwrap_or_else(|| panic!("`{name}` has no group"));
        assert!(
            out.insert(name.to_owned(), (group, inherited)).is_none(),
            "`{name}` is listed twice"
        );
    }
    out
}

#[test]
fn property_reference_matches_the_registry() {
    let documented = documented_properties();
    let registry = folio::style::Properties::new(None, std::iter::empty::<folio::Name>());
    let mut registered = BTreeMap::new();
    for (_, property) in registry.iter() {
        let group = registry.group_name(property.group).to_owned();
        registered.insert(property.name.to_string(), (group, property.inherited));
    }
    let missing: Vec<_> = registered
        .keys()
        .filter(|n| !documented.contains_key(*n))
        .collect();
    // Components' properties, qualified, are checked against the worlds of
    // the examples (`component_properties_are_documented`).
    let unknown: Vec<_> = documented
        .keys()
        .filter(|n| !registered.contains_key(*n) && !n.contains('.'))
        .collect();
    assert!(
        missing.is_empty(),
        "properties missing from docs/guide/properties.md: {missing:?}"
    );
    assert!(
        unknown.is_empty(),
        "docs/guide/properties.md lists properties the registry does not have: {unknown:?}"
    );
    for (name, entry) in &registered {
        assert_eq!(
            &documented[name], entry,
            "`{name}`: (group, inherited) in docs/guide/properties.md"
        );
    }
    assert!(folio::style::Properties::is_office("docx-style"));
}

/// The components in use add no property the reference leaves out: the
/// registry of every example project's builds, read through the world.
#[test]
fn component_properties_are_documented() {
    let documented = documented_properties();
    // Every component property the examples' worlds have, with whether it
    // is inherited.
    let mut registered = BTreeMap::new();
    for project in projects() {
        let root = guide().join("examples").join(&project);
        let mut loader = folio::loader::Loader::new(&root).unwrap();
        let mut world = loader.world(folio::World::builder()).unwrap();
        let mut warnings = Vec::new();
        loader.load(&mut world, &mut warnings).unwrap();
        // The stylesheet and command-line examples declare no components:
        // declare every first-party one, so that their properties register.
        let manifest = fs::read_to_string(root.join("folio.toml")).unwrap();
        assert!(!manifest.contains("[components]"), "{project}");
        world
            .set_manifest(&format!(
                "[components]\ncitations = {{}}\nexam = {{}}\ninputs = {{}}\n\
                 multicol = {{}}\nplot = {{}}\nunits = {{}}\ndraw3d = {{}}\n\n{manifest}"
            ))
            .unwrap();
        let variant = world.manifest().variants.first().map(|v| v.name.v.clone());
        let styled = folio::styles(&world, folio::Target::Pdf, variant.as_ref())
            .unwrap()
            .unwrap_or_else(|| panic!("{project} cannot be styled"));
        for (_, property) in styled.properties.iter() {
            let name = property.name.to_string();
            if folio::style::Properties::is_office(&name) {
                continue;
            }
            assert!(
                documented.contains_key(&name),
                "{project}: `{name}` is missing from docs/guide/properties.md"
            );
            if name.contains('.') {
                registered.insert(name, property.inherited);
            }
        }
    }
    // And the reference lists no component property they lack, each
    // inherited as the reference says.
    for (name, (_, inherited)) in documented.iter().filter(|(n, _)| n.contains('.')) {
        assert_eq!(
            registered.get(name),
            Some(inherited),
            "`{name}` in docs/guide/properties.md: no component has it, or it is inherited \
             otherwise"
        );
    }
}

/// The lines of a help text's section, such as `Commands:` or
/// `Arguments:`, up to the blank line that ends it.
fn help_section<'a>(help: &'a str, title: &str) -> Vec<&'a str> {
    help.lines()
        .skip_while(|l| !l.starts_with(title))
        .skip(1)
        .take_while(|l| !l.trim().is_empty())
        .collect()
}

/// What a help text lists: its options, such as `--variant` (without
/// `--help`), and its arguments, such as `<SELECTOR>` and `[DIR]...`.
fn help_names(help: &str) -> BTreeSet<String> {
    let mut out = BTreeSet::new();
    for line in help.lines() {
        let line = line.trim_start();
        if !line.starts_with('-') {
            continue;
        }
        // `-h, --help`, or any other short form before the long one.
        let Some(at) = line.find("--") else {
            continue;
        };
        let name: String = line[at + 2..]
            .chars()
            .take_while(|c| c.is_ascii_alphanumeric() || *c == '-')
            .collect();
        if name != "help" {
            out.insert(format!("--{name}"));
        }
    }
    for line in help_section(help, "Arguments:") {
        // A long help text writes each description on the next lines.
        if let Some(name) = line
            .split_whitespace()
            .next()
            .filter(|n| n.starts_with('<') || n.starts_with('['))
        {
            out.insert(name.to_owned());
        }
    }
    out
}

/// The commands of a help text's `Commands:` section, without `help` and
/// those not yet supported.
fn help_commands(help: &str) -> BTreeSet<String> {
    help_section(help, "Commands:")
        .into_iter()
        .filter(|l| !l.contains("not yet supported"))
        .filter_map(|l| l.split_whitespace().next())
        .filter(|name| *name != "help")
        .map(str::to_owned)
        .collect()
}

/// The commands `cli.md` has a section for, with the options and arguments
/// the first cells of its tables name.
fn documented_commands() -> BTreeMap<String, BTreeSet<String>> {
    let mut out: BTreeMap<String, BTreeSet<String>> = BTreeMap::new();
    let mut command: Option<String> = None;
    for line in page("cli.md").lines() {
        if let Some(heading) = line.strip_prefix("## ") {
            command = heading
                .strip_prefix("`folio ")
                .and_then(|h| h.strip_suffix('`'))
                .map(str::to_owned);
            if let Some(command) = &command {
                out.entry(command.clone()).or_default();
            }
            continue;
        }
        let (Some(command), Some(row)) = (&command, line.strip_prefix("| ")) else {
            continue;
        };
        let first = row.split(" | ").next().unwrap();
        // The code spans of the first cell: `--variant <VARIANT>`, `[DIR]`.
        for (i, span) in first.split('`').enumerate() {
            if i % 2 == 0 {
                continue;
            }
            let word = span.split_whitespace().next().unwrap_or_default();
            let name = if let Some(rest) = word.strip_prefix("--") {
                let name: String = rest
                    .chars()
                    .take_while(|c| *c == '-' || c.is_ascii_alphanumeric())
                    .collect();
                format!("--{name}")
            } else if word.starts_with('<') || word.starts_with('[') {
                word.to_owned()
            } else {
                continue;
            };
            out.get_mut(command).unwrap().insert(name);
        }
    }
    out
}

#[test]
fn cli_commands_match_help() {
    let documented = documented_commands();
    // Every command Folio supports at present has a section, a command with
    // subcommands one for each of them.
    let mut supported = BTreeSet::new();
    for command in help_commands(&folio_plain(&["--help"])) {
        let help = folio_plain(&[&command, "--help"]);
        let subcommands = help_commands(&help);
        // A command that also runs without a subcommand, as `folio
        // components` lists the components, has a section of its own.
        let alone = help.lines().any(|l| {
            l.trim_start().trim_start_matches("Usage:").trim()
                == format!("folio {command} [OPTIONS]")
        });
        if subcommands.is_empty() || alone {
            supported.insert(command.clone());
        }
        supported.extend(subcommands.iter().map(|sub| format!("{command} {sub}")));
    }
    let sections: BTreeSet<String> = documented.keys().cloned().collect();
    assert_eq!(sections, supported, "the commands of cli.md");

    for (command, names) in &documented {
        let mut args: Vec<&str> = command.split(' ').collect();
        args.push("--help");
        let help = help_names(&folio_plain(&args));
        assert_eq!(
            names, &help,
            "the options and arguments cli.md lists for `folio {command}`, and those `--help` prints"
        );
    }
}

/// Every relative link of these pages leads to a file or folder that
/// exists.
#[test]
fn relative_links_exist() {
    for name in ["stylesheets.md", "properties.md", "cli.md"] {
        let text = page(name);
        let mut rest = text.as_str();
        while let Some(at) = rest.find("](") {
            rest = &rest[at + 2..];
            let target = &rest[..rest.find(')').unwrap()];
            let path = target.split('#').next().unwrap();
            if path.is_empty() || path.contains("://") {
                continue;
            }
            assert!(
                guide().join(path).exists(),
                "{name} links to `{target}`, which does not exist"
            );
        }
    }
}
