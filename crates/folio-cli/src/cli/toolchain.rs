//! The compiler pin (SPEC §2.4): running the version that `folio.toml`
//! pins from the toolchain cache, checking the pin, and `folio toolchain
//! install` (SPEC §12.1, §14.3).

use std::ffi::OsString;
use std::fs;
use std::path::{Path, PathBuf};
use std::process::{Command, ExitCode, Stdio};
use std::time::{Duration, Instant};

use clap::{Args, Subcommand};
use folio::diag::TextFiles;
use folio::pin;
use folio::toolchain::{self, Channel, Curl, InstallError, Toolchains};
use folio::{Diagnostic, Manifest, World};
use folio_syntax::{DiagSpan, Spanned};
use semver::Version;

use super::build::{error, print};
use super::project::{self, MANIFEST};
use super::{Color, FAILURE};

/// The environment variable that a `folio` that hands a build to the
/// pinned version sets, to its own version. The pinned version then does
/// not hand the build on again.
const DISPATCHED: &str = "FOLIO_DISPATCHED_BY";

/// The arguments of `folio toolchain`.
#[derive(Debug, Args)]
pub(crate) struct ToolchainArgs {
    #[command(subcommand)]
    command: ToolchainCommand,
}

#[derive(Debug, Subcommand)]
enum ToolchainCommand {
    /// Download a compiler version from the Folio release channel, verify
    /// its signature and install it into the toolchain cache
    Install(InstallArgs),
}

/// The arguments of `folio toolchain install`.
#[derive(Debug, Args)]
struct InstallArgs {
    /// The version, such as 1.2.0 [default: the version that the project's
    /// folio.toml pins]
    #[arg(value_name = "VERSION", value_parser = parse_version)]
    version: Option<Version>,

    /// The project directory, whose pin to install when no version is given
    #[arg(long, value_name = "DIR")]
    root: Option<PathBuf>,

    /// When to colour diagnostics
    #[arg(long, value_enum, value_name = "WHEN", default_value_t = Color::Auto)]
    color: Color,
}

fn parse_version(text: &str) -> Result<Version, String> {
    Version::parse(text).map_err(|_| "expected an exact version, such as 1.2.0".into())
}

/// Runs `folio toolchain`.
pub(crate) fn toolchain(args: &ToolchainArgs) -> ExitCode {
    match &args.command {
        ToolchainCommand::Install(args) => install(args),
    }
}

/// Runs `folio toolchain install`.
fn install(args: &InstallArgs) -> ExitCode {
    let color = args.color.enabled();
    let fail = |message: String, hints: &[&str]| {
        let mut error = error(message);
        for hint in hints {
            error = error.with_hint(*hint);
        }
        print(&TextFiles::new(), &[error], color);
        ExitCode::from(FAILURE)
    };
    let version = match &args.version {
        Some(version) => version.clone(),
        None => match project_pin(args.root.as_deref()) {
            Ok(version) => version,
            Err(message) => {
                return fail(
                    message,
                    &["name the version: `folio toolchain install 1.2.0`"],
                );
            }
        },
    };
    let Some(dir) = Toolchains::default_dir() else {
        return fail(
            "there is no cache directory to install into".into(),
            &["set FOLIO_CACHE_DIR to a directory"],
        );
    };
    let toolchains = Toolchains::new(dir);
    match toolchain::install(&version, &Channel::official(), &Curl, &toolchains) {
        Ok(installed) => {
            if installed.already {
                errln!(
                    "Folio {version} is already installed at {}",
                    installed.path.display()
                );
            } else {
                errln!("installed Folio {version} at {}", installed.path.display());
            }
            let floor = toolchain::security_fixes_from(Some(&toolchains));
            if version < floor {
                let warning = Diagnostic::warning(
                    DiagSpan::detached(),
                    format!("Folio {version} no longer receives security fixes"),
                )
                .with_hint(format!("{floor} is the oldest version that does"));
                print(&TextFiles::new(), &[warning], color);
            }
            ExitCode::SUCCESS
        }
        Err(e @ InstallError::ChannelReplayed { serial, stored }) => {
            let what = if serial < stored {
                "lowered the serial"
            } else {
                "published other contents under the same serial"
            };
            let reset = format!(
                "if the Folio project says it {what}, delete `{}`",
                toolchains.stored_channel_path().display()
            );
            fail(
                e.to_string(),
                &[
                    "try again later or on another network; if it keeps happening, tell the \
                     Folio project",
                    &reset,
                ],
            )
        }
        Err(e @ InstallError::NoBinary { .. }) => {
            let source = format!(
                "check the version; if it was released for other platforms, build it from \
                 source at its tag `v{version}`, as the README's Install section says: {}#install",
                env!("CARGO_PKG_REPOSITORY")
            );
            let mut hints = vec![source.as_str()];
            // Only a version the project pins can be built around this way.
            if args.version.is_none() {
                hints.push(
                    "or pass `--compiler current` to build, check or format the project with \
                     this Folio instead",
                );
            }
            fail(e.to_string(), &hints)
        }
        // Releases are paused (D-75-6): there is nothing to install.
        Err(e @ InstallError::NoKeys) if !toolchain::can_install() => fail(
            e.to_string(),
            &[
                "releases are paused: no version of Folio has been released",
                "`--compiler current` builds a project with this version",
            ],
        ),
        Err(e) => fail(e.to_string(), &[]),
    }
}

/// The compiler version that the project's `folio.toml` pins.
fn project_pin(root: Option<&Path>) -> Result<Version, String> {
    let root = project::find_root(root)?;
    let text = fs::read_to_string(root.join(MANIFEST))
        .map_err(|e| format!("cannot read {MANIFEST}: {e}"))?;
    Manifest::compiler_pin(&text, World::MANIFEST)
        .map(|pin| pin.v)
        .ok_or_else(|| format!("{MANIFEST} pins no valid compiler version"))
}

/// Hands the command line (`args`, without the program name) to the
/// compiler version that a project's manifest pins, when the command builds,
/// checks, formats, queries, locks the fonts of or watches a project, the pin is another version, it is
/// installed, and `--compiler current` was not given. Returns the exit
/// status of the pinned version, or `None` when this version runs the
/// command. A pinned version without `folio watch`, `folio query` or
/// `folio check --report overrides` is an error for that command, which
/// suggests `--compiler current` ([`Feature`]).
///
/// It runs before the arguments are parsed and reads only `--root`,
/// `--compiler` and `--color` from them, and only `project.compiler` from
/// the manifest, so that flags, keys or an edition that only the pinned
/// version knows still reach it. A pin this version cannot run is reported
/// by [`check`] once the manifest is parsed.
pub(crate) fn dispatch(args: &[OsString]) -> Option<ExitCode> {
    if !matches!(
        args.first()?.to_str()?,
        "build" | "check" | "fmt" | "fonts" | "present" | "promote" | "query" | "watch"
    ) {
        return None;
    }
    let mut root = None;
    let mut current = false;
    let mut color = Color::Auto;
    let mut rest = args[1..].iter();
    while let Some(arg) = rest.next() {
        let Some(arg) = arg.to_str() else { continue };
        if arg == "--" {
            break;
        }
        let Some((flag, value)) = arg
            .strip_prefix("--")
            .map(|flag| match flag.split_once('=') {
                Some((flag, value)) => (flag, Some(OsString::from(value))),
                None => (flag, None),
            })
        else {
            continue;
        };
        if !matches!(flag, "root" | "compiler" | "color") {
            continue;
        }
        let Some(value) = value.or_else(|| rest.next().cloned()) else {
            break;
        };
        match flag {
            "root" => root = Some(PathBuf::from(value)),
            "compiler" => current = value == "current",
            _ => {
                color = match value.to_str() {
                    Some("always") => Color::Always,
                    Some("never") => Color::Never,
                    _ => Color::Auto,
                }
            }
        }
    }
    let root = project::find_root(root.as_deref()).ok()?;
    let manifest = fs::read_to_string(root.join(MANIFEST)).ok()?;
    dispatch_to_pin(&manifest, args, current, color.enabled())
}

/// [`dispatch`], given the manifest's text.
fn dispatch_to_pin(
    manifest: &str,
    args: &[OsString],
    current: bool,
    color: bool,
) -> Option<ExitCode> {
    let pin = Manifest::compiler_pin(manifest, World::MANIFEST)?;
    if current || pin.v.to_string() == folio::VERSION || std::env::var_os(DISPATCHED).is_some() {
        return None;
    }
    let toolchains = Toolchains::default_dir().map(Toolchains::new)?;
    let binary = toolchains.get(&pin.v)?;
    // The pinned version may predate what is known of security fixes.
    let floor = toolchain::security_fixes_from(Some(&toolchains));
    if pin.v < floor {
        let mut files = TextFiles::new();
        files.insert(World::MANIFEST, MANIFEST, manifest.to_owned());
        print(&files, &[unfixed(pin.span, &pin.v, &floor)], color);
    }
    for feature in Feature::of(args) {
        let Err(why) = feature.probe(&binary) else {
            continue;
        };
        if let Some(why) = why {
            return Some(cannot_run(&binary, &pin.v, &why, color));
        }
        let mut files = TextFiles::new();
        files.insert(World::MANIFEST, MANIFEST, manifest.to_owned());
        let error = Diagnostic::error(
            pin.span,
            format!(
                "the project pins compiler {}, which has no `folio {}`",
                pin.v,
                feature.name()
            ),
        )
        .with_hint(format!(
            "`folio {} --compiler current` {} with Folio {} instead; {} may differ from what \
             Folio {} gives",
            feature.command(),
            feature.does(),
            folio::VERSION,
            feature.differs(),
            pin.v
        ));
        print(&files, &[error], color);
        return Some(ExitCode::from(FAILURE));
    }
    let mut command = Command::new(&binary);
    command.args(args).env(DISPATCHED, folio::VERSION);
    Some(run(command, &binary, &pin.v, color))
}

/// A command, or a flag of one, that a pinned version may predate. Versions
/// before it parse it and reject it as not yet supported, so the pinned
/// binary is asked first whether it has it, and a version without it is an
/// error that suggests `--compiler current` (SPEC §2.4).
#[derive(Debug, Copy, Clone, Eq, PartialEq)]
enum Feature {
    /// `folio watch`.
    Watch,
    /// `folio present`.
    Present,
    /// `folio query`.
    Query,
    /// `folio check --report overrides`.
    ReportOverrides,
    /// `folio check --report export`.
    CheckReportExport,
    /// `folio build --report export`.
    BuildReportExport,
    /// `folio fonts lock`.
    FontsLock,
    /// `folio build --ci`.
    BuildCi,
    /// `folio check --ci`.
    CheckCi,
}

impl Feature {
    /// The features that a command line asks for among those a pinned
    /// version may lack, such as both of `check --report overrides --ci`.
    fn of(args: &[OsString]) -> Vec<Self> {
        let Some(command) = args.first().and_then(|a| a.to_str()) else {
            return Vec::new();
        };
        let rest = &args[1..];
        match command {
            "watch" => vec![Self::Watch],
            "present" => vec![Self::Present],
            "query" => vec![Self::Query],
            "fonts" => vec![Self::FontsLock],
            "check" => {
                let reports = values_of(rest, "--report");
                // A value this version does not know is left to the pinned
                // one, which may know it, as `overrides` was before
                // `export`; `--report` without one is a usage error that
                // the pinned version reports.
                [
                    (reports.iter().any(|r| r != "export"), Self::ReportOverrides),
                    (
                        reports.iter().any(|r| r == "export"),
                        Self::CheckReportExport,
                    ),
                    (asks_for(rest, "--ci"), Self::CheckCi),
                ]
                .into_iter()
                .filter_map(|(asked, feature)| asked.then_some(feature))
                .collect()
            }
            "build" => [
                (asks_for(rest, "--ci"), Self::BuildCi),
                (
                    values_of(rest, "--report").iter().any(|r| r == "export"),
                    Self::BuildReportExport,
                ),
            ]
            .into_iter()
            .filter_map(|(asked, feature)| asked.then_some(feature))
            .collect(),
            _ => Vec::new(),
        }
    }

    /// What the error names: `folio query`.
    fn name(self) -> &'static str {
        match self {
            Self::Watch => "watch",
            Self::Present => "present",
            Self::Query => "query",
            Self::ReportOverrides => "check --report overrides",
            Self::CheckReportExport => "check --report export",
            Self::BuildReportExport => "build --report export",
            Self::FontsLock => "fonts lock",
            Self::BuildCi => "build --ci",
            Self::CheckCi => "check --ci",
        }
    }

    /// The command the hint names, before `--compiler current`.
    fn command(self) -> &'static str {
        match self {
            Self::Watch => "watch",
            Self::Present => "present",
            Self::Query => "query <selector>",
            Self::ReportOverrides => "check --report overrides",
            Self::CheckReportExport => "check --report export",
            Self::BuildReportExport => "build --report export",
            Self::FontsLock => "fonts lock",
            Self::BuildCi => "build --ci",
            Self::CheckCi => "check --ci",
        }
    }

    /// What the command does, in the hint.
    fn does(self) -> &'static str {
        match self {
            Self::Watch => "previews and writes the outputs",
            Self::Present => "presents the slides",
            Self::Query => "queries the project",
            Self::ReportOverrides => "checks the project and lists its overrides",
            Self::CheckReportExport => "checks the project and lists its export reports",
            Self::BuildReportExport => "builds the project and lists its export reports",
            Self::FontsLock => "locks the fonts the project uses",
            Self::BuildCi => "builds the project as on a CI server",
            Self::CheckCi => "checks the project as on a CI server",
        }
    }

    /// What may differ, in the hint.
    fn differs(self) -> &'static str {
        match self {
            Self::Watch => "they",
            Self::Present => "the slides",
            Self::Query => "the numbers",
            Self::ReportOverrides => "the diagnostics",
            Self::CheckReportExport => "the diagnostics",
            Self::BuildReportExport => "the outputs",
            Self::FontsLock => "the faces it locks",
            Self::BuildCi => "the outputs",
            Self::CheckCi => "the diagnostics",
        }
    }

    /// Whether a compiler binary has the feature: `Ok` when it has,
    /// `Err(None)` when it has not, and `Err(Some(_))` when it cannot be
    /// run or does not answer within ten seconds.
    ///
    /// A version with `folio watch`, `folio present` or `folio query` shows
    /// the help of `watch --port 0`, `present --port 0` or `query x`; one
    /// before parses them with any
    /// arguments and rejects them. The help of `check` cannot tell, since
    /// versions before `--report overrides` parse the flag, so the check is
    /// run on a directory that does not exist: a version without it
    /// rejects the flag as not yet supported (status 2) before it looks for
    /// the project, and one with it fails to find the project (status 1).
    /// A version before `--ci` rejects the flag as an unknown argument
    /// before it reads `--help`.
    fn probe(self, binary: &Path) -> Result<(), Option<std::io::Error>> {
        let missing;
        let args: Vec<&std::ffi::OsStr> = match self {
            Self::Watch => ["watch", "--port", "0", "--help"]
                .map(|a| a.as_ref())
                .to_vec(),
            Self::Present => ["present", "--port", "0", "--help"]
                .map(|a| a.as_ref())
                .to_vec(),
            Self::Query => ["query", "x", "--help"].map(|a| a.as_ref()).to_vec(),
            Self::FontsLock => ["fonts", "lock", "--help"].map(|a| a.as_ref()).to_vec(),
            Self::BuildCi => ["build", "--ci", "--help"].map(|a| a.as_ref()).to_vec(),
            Self::CheckCi => ["check", "--ci", "--help"].map(|a| a.as_ref()).to_vec(),
            Self::ReportOverrides | Self::CheckReportExport | Self::BuildReportExport => {
                missing = missing_dir();
                let (command, what) = match self {
                    Self::ReportOverrides => ("check", "overrides"),
                    Self::CheckReportExport => ("check", "export"),
                    _ => ("build", "export"),
                };
                vec![
                    command.as_ref(),
                    "--report".as_ref(),
                    what.as_ref(),
                    "--root".as_ref(),
                    missing.as_os_str(),
                ]
            }
        };
        let has = |status: std::process::ExitStatus| match self {
            Self::Watch
            | Self::Present
            | Self::Query
            | Self::FontsLock
            | Self::BuildCi
            | Self::CheckCi => status.success(),
            // Status 1: no project there, so the flag was taken. A version
            // without it says so with status 2; anything else is no
            // answer that it has it.
            Self::ReportOverrides | Self::CheckReportExport | Self::BuildReportExport => {
                status.code() == Some(i32::from(FAILURE))
            }
        };
        let mut child = Command::new(binary)
            .args(&args)
            .env(DISPATCHED, folio::VERSION)
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .spawn()
            .map_err(Some)?;
        let asked = format!("`folio {}`", self.name());
        let deadline = Instant::now() + Duration::from_secs(10);
        loop {
            let why = match child.try_wait() {
                // Killed by a signal: a crash, not an answer.
                Ok(Some(status)) if status.code().is_none() => std::io::Error::other(format!(
                    "asked whether it has {asked}, it ended with {status}"
                )),
                Ok(Some(status)) if has(status) => return Ok(()),
                Ok(Some(_)) => return Err(None),
                Ok(None) if Instant::now() < deadline => {
                    std::thread::sleep(Duration::from_millis(10));
                    continue;
                }
                Ok(None) => std::io::Error::other(format!(
                    "it did not answer whether it has {asked} within ten seconds"
                )),
                Err(error) => error,
            };
            let _ = child.kill();
            let _ = child.wait();
            return Err(Some(why));
        }
    }
}

/// Whether the arguments of `folio build` or `folio check` ask for `flag`,
/// such as `--report`: as a flag, not as the value of another flag
/// (`--root --report`).
fn asks_for(args: &[OsString], flag: &str) -> bool {
    let mut rest = args.iter();
    while let Some(arg) = rest.next() {
        let arg = arg.to_string_lossy();
        if arg == "--" {
            return false;
        }
        if arg == flag || arg.strip_prefix(flag).is_some_and(|v| v.starts_with('=')) {
            return true;
        }
        if CHECK_VALUED.contains(&arg.as_ref()) {
            rest.next();
        }
    }
    false
}

/// The values the arguments of `folio build` or `folio check` give `flag`,
/// such as `--report`, in order: the next argument, or what follows `=`.
fn values_of(args: &[OsString], flag: &str) -> Vec<String> {
    let mut values = Vec::new();
    let mut rest = args.iter();
    while let Some(arg) = rest.next() {
        let arg = arg.to_string_lossy();
        if arg == "--" {
            break;
        }
        if arg == flag {
            if let Some(value) = rest.next() {
                values.push(value.to_string_lossy().into_owned());
            }
        } else if let Some(value) = arg.strip_prefix(flag).and_then(|v| v.strip_prefix('=')) {
            values.push(value.to_owned());
        } else if CHECK_VALUED.contains(&arg.as_ref()) {
            rest.next();
        }
    }
    values
}

/// The flags of `folio check` that take a value as the next argument,
/// other than `--report` (a test keeps them in step with the command line);
/// `folio build` has the same, as their shared flags.
const CHECK_VALUED: &[&str] = &[
    "--entry",
    "--variant",
    "--versions",
    "--target",
    "--today",
    "--office",
    "--root",
    "--compiler",
    "--color",
    "--diagnostics",
];

/// A path in the temporary directory where nothing is: no project can be
/// found there. Nothing is created, so a temporary directory that cannot
/// be written to does not matter.
fn missing_dir() -> PathBuf {
    let mut n = 0u32;
    loop {
        let dir =
            std::env::temp_dir().join(format!("folio-probe-{}-{n}/nowhere", std::process::id()));
        if n >= 1000
            || dir
                .parent()
                .is_some_and(|p| fs::symlink_metadata(p).is_err())
        {
            return dir;
        }
        n += 1;
    }
}

/// Runs the pinned version in place of this process, where the platform
/// allows it, so that it receives signals as this process would.
#[cfg(unix)]
fn run(mut command: Command, binary: &Path, version: &Version, color: bool) -> ExitCode {
    use std::os::unix::process::CommandExt;
    let error = command.exec();
    cannot_run(binary, version, &error, color)
}

/// Runs the pinned version and exits with its status.
#[cfg(not(unix))]
fn run(mut command: Command, binary: &Path, version: &Version, color: bool) -> ExitCode {
    match command.status() {
        Ok(status) => match status.code() {
            Some(code) => ExitCode::from(u8::try_from(code).unwrap_or(FAILURE)),
            None => ExitCode::from(FAILURE),
        },
        Err(error) => cannot_run(binary, version, &error, color),
    }
}

fn cannot_run(binary: &Path, version: &Version, why: &std::io::Error, color: bool) -> ExitCode {
    let error = error(format!(
        "cannot run Folio {version} at `{}`: {why}",
        binary.display()
    ))
    .with_hint(match toolchain::can_install() {
        true => format!(
            "`folio toolchain install {version}` installs it, after removing `{}`",
            binary.parent().unwrap_or(binary).display()
        ),
        // Releases are paused (D-75-6): nothing can be installed.
        false => "`--compiler current` builds with this version instead".into(),
    });
    print(&TextFiles::new(), &[error], color);
    ExitCode::from(FAILURE)
}

/// Checks the compiler version that the manifest pins, for a build that
/// this version runs (SPEC §2.4, §14.3): with another pin, the build fails,
/// as when the pinned version is not installed, unless `--compiler current`
/// asks for this one, which is a warning. A pin below the oldest version
/// that still receives security fixes is a warning, and so is a pinned
/// pre-release other than this version ([`folio::pin`]).
pub(crate) fn check(manifest: &Manifest, current: bool) -> Option<Diagnostic> {
    check_version(&manifest.project.compiler, current)
}

/// Whether the toolchain cache holds a version, which commands are handed
/// to when a project pins it.
pub(crate) fn is_installed(version: &Version) -> bool {
    Toolchains::default_dir()
        .map(Toolchains::new)
        .is_some_and(|t| t.get(version).is_some())
}

/// [`check`], given the pin alone, as [`Manifest::compiler_pin`] reads it.
pub(crate) fn check_version(
    pinned: &Spanned<Version, DiagSpan>,
    current: bool,
) -> Option<Diagnostic> {
    let dispatched = std::env::var_os(DISPATCHED);
    let toolchains = Toolchains::default_dir().map(Toolchains::new);
    let floor = toolchain::security_fixes_from(toolchains.as_ref());
    check_pin(
        pinned,
        current,
        dispatched.as_ref(),
        toolchains.as_ref(),
        &floor,
        toolchain::can_install(),
    )
}

/// [`check`], given what it reads from the environment: the version that
/// handed the build to this one, the toolchain cache and the oldest version
/// that still receives security fixes, and whether a release can be
/// installed (D-75-6: not while releases are paused).
fn check_pin(
    pinned: &Spanned<Version, DiagSpan>,
    current: bool,
    dispatched: Option<&OsString>,
    toolchains: Option<&Toolchains>,
    floor: &Version,
    installable: bool,
) -> Option<Diagnostic> {
    let version = folio::VERSION;
    if pinned.v.to_string() == version {
        // The version that handed the build on warned already.
        return (dispatched.is_none() && pinned.v < *floor)
            .then(|| unfixed(pinned.span, &pinned.v, floor));
    }
    // Pre-releases are not on the release channel, so a project that pins
    // one builds with any version (D-2029-1). A binary that stands in the
    // cache for another version is still an error.
    if dispatched.is_none()
        && let Some(warning) = pin::prerelease_warning(pinned)
    {
        return Some(warning);
    }
    if current {
        return Some(Diagnostic::warning(
            pinned.span,
            format!(
                "building with Folio {version}, not the pinned {}: the output may differ",
                pinned.v
            ),
        ));
    }
    let error = Diagnostic::error(
        pinned.span,
        format!(
            "the project pins compiler {}, but this is Folio {version}",
            pinned.v
        ),
    );
    Some(match (dispatched, toolchains) {
        (Some(by), Some(toolchains)) => error
            .with_hint(format!(
                "Folio {} ran this binary, which `{}` holds for {}",
                by.to_string_lossy(),
                toolchains.binary(&pinned.v).display(),
                pinned.v
            ))
            .with_hint(match installable {
                true => format!(
                    "remove that directory and run `folio toolchain install {}`, or unset \
                     {DISPATCHED} if it was not set by Folio",
                    pinned.v
                ),
                // Releases are paused (D-75-6): nothing can be installed.
                false => format!(
                    "remove that directory and build with `--compiler current`, or unset \
                     {DISPATCHED} if it was not set by Folio"
                ),
            }),
        (_, None) => error
            .with_hint("there is no toolchain cache to find it in")
            .with_hint("set FOLIO_CACHE_DIR to the directory that holds `toolchains`"),
        (None, Some(_)) if !installable => error
            .with_hint("`--compiler current` builds with this version instead")
            .with_hint(format!(
                "Folio {} is not installed, and none can be: releases are paused and no \
                 version of Folio has been released",
                pinned.v
            )),
        (None, Some(_)) => error
            .with_hint(format!(
                "Folio {} is not installed: `folio toolchain install {}` installs it",
                pinned.v, pinned.v
            ))
            .with_hint("`--compiler current` builds with this version instead"),
    })
}

/// The warning that a pinned version no longer receives security fixes.
fn unfixed(span: DiagSpan, pinned: &Version, floor: &Version) -> Diagnostic {
    Diagnostic::warning(
        span,
        format!("compiler {pinned} no longer receives security fixes"),
    )
    .with_hint(format!(
        "{floor} is the oldest version that does; pinning a newer version may change the output"
    ))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn knows_the_flags_of_check_and_build_that_take_values() {
        use clap::CommandFactory;
        let cli = super::super::Cli::command();
        let mut known: Vec<String> = CHECK_VALUED.iter().map(|a| a.to_string()).collect();
        known.sort();
        for command in ["check", "build"] {
            let mut valued: Vec<String> = cli
                .find_subcommand(command)
                .unwrap()
                .get_arguments()
                // `--strict=report` takes its value only after `=`.
                .filter(|a| a.get_action().takes_values() && !a.is_require_equals_set())
                .filter_map(|a| a.get_long().map(|long| format!("--{long}")))
                .filter(|a| a != "--report")
                .collect();
            valued.sort();
            assert_eq!(valued, known, "{command}");
        }
    }

    #[test]
    fn finds_the_features_a_pin_may_lack() {
        let of = |args: &[&str]| Feature::of(&args.iter().map(OsString::from).collect::<Vec<_>>());
        assert_eq!(of(&["watch"]), vec![Feature::Watch]);
        assert_eq!(of(&["query", "question"]), vec![Feature::Query]);
        assert_eq!(of(&["fonts", "lock"]), vec![Feature::FontsLock]);
        assert_eq!(
            of(&["check", "--report", "overrides"]),
            vec![Feature::ReportOverrides]
        );
        assert_eq!(
            of(&["check", "--layout", "--report=overrides"]),
            vec![Feature::ReportOverrides]
        );
        assert_eq!(of(&["check"]), Vec::<Feature>::new());
        // The value of another flag, or an argument after `--`, is not the flag.
        assert_eq!(of(&["check", "--root", "--report"]), Vec::<Feature>::new());
        assert_eq!(
            of(&["check", "--variant", "--report", "--layout"]),
            Vec::<Feature>::new()
        );
        assert_eq!(of(&["check", "--", "--report"]), Vec::<Feature>::new());
        assert_eq!(of(&["build", "--report"]), Vec::<Feature>::new());
        assert_eq!(of(&["check", "--report"]), Vec::<Feature>::new());
        assert_eq!(of(&["build", "--ci"]), vec![Feature::BuildCi]);
        assert_eq!(of(&["check", "--layout", "--ci"]), vec![Feature::CheckCi]);
        assert_eq!(of(&["build", "--root", "--ci"]), Vec::<Feature>::new());
        assert_eq!(of(&["build", "--", "--ci"]), Vec::<Feature>::new());
        assert_eq!(of(&["watch", "--ci"]), vec![Feature::Watch]);
        assert_eq!(
            of(&["check", "--report", "overrides", "--ci"]),
            vec![Feature::ReportOverrides, Feature::CheckCi]
        );
        assert_eq!(
            of(&["check", "--report", "export"]),
            vec![Feature::CheckReportExport]
        );
        assert_eq!(
            of(&["check", "--report=export", "--report", "overrides"]),
            vec![Feature::ReportOverrides, Feature::CheckReportExport]
        );
        assert_eq!(
            of(&["build", "--report", "export", "--ci"]),
            vec![Feature::BuildCi, Feature::BuildReportExport]
        );
        assert_eq!(
            of(&["build", "--root", "--report", "export"]),
            Vec::<Feature>::new()
        );
    }

    const MANIFEST: &str = "[project]\nentry = \"main.fol\"\nedition = \"2027\"\n\
        compiler = \"0.1.0-alpha.10\"\n";

    fn checked(pin: &str, current: bool, dispatched: bool, floor: &str) -> Option<Diagnostic> {
        checked_with(pin, current, dispatched, floor, true)
    }

    fn checked_with(
        pin: &str,
        current: bool,
        dispatched: bool,
        floor: &str,
        installable: bool,
    ) -> Option<Diagnostic> {
        let world = World::new(&MANIFEST.replace(folio::VERSION, pin)).unwrap();
        let toolchains = Toolchains::new("/cache/toolchains");
        let by = OsString::from("9.9.9");
        check_pin(
            &world.manifest().project.compiler,
            current,
            dispatched.then_some(&by),
            Some(&toolchains),
            &Version::parse(floor).unwrap(),
            installable,
        )
    }

    #[test]
    fn checks_the_pin() {
        assert_eq!(checked(folio::VERSION, false, false, "0.0.0"), None);

        let missing = checked("99.0.0", false, false, "0.0.0").unwrap();
        assert!(missing.is_error());
        assert!(
            missing
                .hints
                .iter()
                .any(|h| h.contains("`folio toolchain install 99.0.0`")),
            "{missing:?}"
        );

        // While releases are paused, nothing can be installed (D-75-6): the
        // hint leads with `--compiler current` and suggests no install.
        let paused = checked_with("99.0.0", false, false, "0.0.0", false).unwrap();
        assert!(paused.is_error());
        assert!(
            paused.hints[0].contains("`--compiler current`"),
            "{paused:?}"
        );
        assert!(
            paused.hints[1].contains("releases are paused"),
            "{paused:?}"
        );
        assert!(
            paused
                .hints
                .iter()
                .all(|h| !h.contains("toolchain install")),
            "{paused:?}"
        );

        let current = checked("99.0.0", true, false, "0.0.0").unwrap();
        assert!(!current.is_error());

        // An installed binary that is not the version it is installed as.
        let damaged = checked("99.0.0", false, true, "0.0.0").unwrap();
        assert!(damaged.is_error());
        assert!(damaged.hints[0].contains("Folio 9.9.9 ran this binary"));
    }

    #[test]
    fn warns_of_pins_without_security_fixes() {
        let old = checked(folio::VERSION, false, false, "100.0.0").unwrap();
        assert!(!old.is_error());
        assert!(old.message.contains("no longer receives security fixes"));
        assert!(old.hints[0].contains("100.0.0"));
        // The version that handed the build on warned already.
        assert_eq!(checked(folio::VERSION, false, true, "100.0.0"), None);
    }
}
