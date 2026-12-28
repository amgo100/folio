//! `folio-release`: the maintainer's tool for publishing a Folio release
//! on the release channel (SPEC §14.3). `docs/release.md` gives the order
//! in which the maintainer runs it; the scripts in `scripts/release/` wrap
//! it.
//!
//! - `keygen` makes the release key: it writes the private half to a new
//!   file outside any repository and prints the public half in the form
//!   that `folio::toolchain::RELEASE_KEYS` takes.
//! - `sign` writes the `.sig` of each release file, as `folio toolchain
//!   install` verifies it ([`folio::toolchain::signed_message`]).
//! - `channel` writes the next `channel.toml` from the last published one,
//!   with a higher serial.
//! - `hash` prints the SHA-256 of files; `asset-name` names a target's
//!   binary on the channel; `licences` collects the licence texts of the
//!   crates a target's binary is built from.
//!
//! The private key is read from a file the maintainer names, never from an
//! environment variable or the command line, and nothing prints it.

#![forbid(unsafe_code)]

use std::fs;
use std::io::{self, Write as _};
use std::path::{Path, PathBuf};
use std::process::ExitCode;

use clap::{Parser, Subcommand};
use ed25519_dalek::{Signer as _, SigningKey, VerifyingKey};
use folio::toolchain::{self, ChannelInfo};
use semver::Version;
use sha2::{Digest, Sha256};

mod licences;

/// The release targets: the Rust target triple of each binary on the
/// channel and the name `folio toolchain install` looks for on a host of
/// that target ([`toolchain::asset_name`]: `folio-{arch}-{os}`).
const TARGETS: &[(&str, &str)] = &[
    ("x86_64-unknown-linux-gnu", "folio-x86_64-linux"),
    ("x86_64-pc-windows-gnu", "folio-x86_64-windows.exe"),
    ("aarch64-apple-darwin", "folio-aarch64-macos"),
];

/// The target of a pre-release for Windows
/// (`scripts/release/build-windows.ps1`), built on Windows itself: it has
/// licences and no binary on the channel.
const PRERELEASE_TARGET: &str = "x86_64-pc-windows-msvc";

/// The first line of a private key file, which names its format.
const KEY_HEADER: &str = "folio release key 1";

/// The name of the channel's file about its releases.
const CHANNEL_FILE: &str = "channel.toml";

/// The first release, which published the first `channel.toml`. A checkout
/// of a later version never writes serial 1 (`channel --first`), even where
/// the channel's latest release seems to have no `channel.toml`.
const FIRST_RELEASE: Version = Version::new(0, 1, 0);

#[derive(Debug, Parser)]
#[command(
    name = "folio-release",
    about = "Publish a Folio release (docs/release.md)"
)]
struct Cli {
    #[command(subcommand)]
    command: Command,
}

#[derive(Debug, Subcommand)]
enum Command {
    /// Make a release key: write its private half to a new file outside any
    /// repository, and print its public half for `RELEASE_KEYS`.
    Keygen {
        /// The file to create for the private key. It must not exist, and
        /// must not be inside a Git repository.
        key: PathBuf,
    },
    /// Print the public half of a release key, for `RELEASE_KEYS`.
    PublicKey {
        /// The private key file.
        key: PathBuf,
        /// Print it as 64 hexadecimal digits, as `verify --public-key`
        /// takes it.
        #[arg(long)]
        hex: bool,
    },
    /// Sign release files: write `<file>.sig` beside each.
    Sign {
        /// The private key file.
        #[arg(long)]
        key: PathBuf,
        /// The version released, which the binaries' paths on the channel
        /// name. It must be the version of the checkout this tool is built
        /// from, which is the version the binaries were built as.
        #[arg(long)]
        version: Version,
        /// Sign with a key that the compiler built from this checkout does
        /// not trust (`RELEASE_KEYS`), for a rehearsal or a test.
        #[arg(long)]
        allow_untrusted_key: bool,
        /// The files: `channel.toml` and binaries named as `asset-name`
        /// names them.
        #[arg(required = true)]
        files: Vec<PathBuf>,
    },
    /// Check the signatures of release files.
    Verify {
        /// The public key, as 64 hexadecimal digits; by default the keys in
        /// `RELEASE_KEYS`.
        #[arg(long)]
        public_key: Option<String>,
        /// The version released.
        #[arg(long)]
        version: Version,
        /// The files, each with its `.sig` beside it.
        #[arg(required = true)]
        files: Vec<PathBuf>,
    },
    /// Write the next `channel.toml`, with a serial one above the last
    /// published one.
    Channel {
        /// The `channel.toml` published last.
        #[arg(long, required_unless_present = "first", conflicts_with = "first")]
        previous: Option<PathBuf>,
        /// There is no published `channel.toml` yet: start at serial 1.
        #[arg(long)]
        first: bool,
        /// The oldest compiler version that still receives security fixes.
        #[arg(long)]
        security_fixes_from: Version,
        /// The file to write. It must not exist.
        #[arg(long)]
        out: PathBuf,
        /// The channel whose published `channel.toml` is checked: with
        /// `--first`, that there is none; with `--previous`, that the
        /// previous file is not older. A rehearsal passes a `file://` URL.
        #[arg(long, default_value = toolchain::CHANNEL_URL)]
        channel_url: String,
    },
    /// Print the SHA-256 of files, as `sha256sum` does.
    Hash {
        /// The files.
        #[arg(required = true)]
        files: Vec<PathBuf>,
    },
    /// Print the name of a target's binary on the channel.
    AssetName {
        /// The Rust target triple.
        target: String,
    },
    /// Write the licence texts of the crates that a target's `folio` is
    /// built from, with the fonts and derived code that NOTICE lists.
    Licences {
        /// The Rust target triple.
        #[arg(long)]
        target: String,
        /// The file to write.
        #[arg(long)]
        out: PathBuf,
        /// The package built: `folio-cli`, the released binary, or
        /// `folio-node`, the addon for host applications, which is built
        /// for any target.
        #[arg(long, default_value = licences::BINARY_PACKAGE)]
        package: String,
    },
}

fn main() -> ExitCode {
    match run(Cli::parse().command) {
        Ok(()) => ExitCode::SUCCESS,
        Err(message) => {
            eprintln!("error: {message}");
            ExitCode::FAILURE
        }
    }
}

fn run(command: Command) -> Result<(), String> {
    match command {
        Command::Keygen { key } => keygen(&key),
        Command::PublicKey { key, hex: as_hex } => {
            let public = read_key(&key)?.verifying_key();
            match as_hex {
                true => println!("{}", hex(public.as_bytes())),
                false => println!("{}", rust_key(&public)),
            }
            Ok(())
        }
        Command::Sign {
            key,
            version,
            allow_untrusted_key,
            files,
        } => sign(&key, &version, allow_untrusted_key, &files),
        Command::Verify {
            public_key,
            version,
            files,
        } => verify(public_key.as_deref(), &version, &files),
        Command::Channel {
            previous,
            first: _,
            security_fixes_from,
            out,
            channel_url,
        } => channel(
            previous.as_deref(),
            &security_fixes_from,
            &out,
            &published(&channel_url),
        ),
        Command::Hash { files } => {
            for file in &files {
                let bytes = read(file)?;
                println!("{}  {}", hex(&Sha256::digest(&bytes)), file_name(file)?);
            }
            Ok(())
        }
        Command::AssetName { target } => {
            println!("{}", asset_name(&target)?);
            Ok(())
        }
        Command::Licences {
            target,
            out,
            package,
        } => {
            match package.as_str() {
                licences::BINARY_PACKAGE if target == PRERELEASE_TARGET => {}
                licences::BINARY_PACKAGE => {
                    asset_name(&target)?;
                }
                licences::ADDON_PACKAGE => {}
                _ => {
                    return Err(format!(
                        "`{package}` is not built for hosts or releases; it is `{}` or `{}`",
                        licences::BINARY_PACKAGE,
                        licences::ADDON_PACKAGE
                    ));
                }
            }
            let text = licences::collect(&workspace_root(), &target, &package)?;
            fs::write(&out, text).map_err(|e| format!("cannot write `{}`: {e}", out.display()))
        }
    }
}

/// The name of a target's binary on the channel.
fn asset_name(target: &str) -> Result<&'static str, String> {
    TARGETS
        .iter()
        .find(|(t, _)| *t == target)
        .map(|(_, name)| *name)
        .ok_or_else(|| {
            let known: Vec<_> = TARGETS.iter().map(|(t, _)| *t).collect();
            format!(
                "`{target}` is not a release target; they are {}",
                known.join(", ")
            )
        })
}

/// The root of the workspace this tool is built from.
fn workspace_root() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("../..")
}

fn keygen(path: &Path) -> Result<(), String> {
    let parent = match path.parent() {
        Some(p) if !p.as_os_str().is_empty() => p,
        _ => Path::new("."),
    };
    let parent = parent.canonicalize().map_err(|e| {
        format!(
            "cannot find the directory of `{}`: {e}; create it first",
            path.display()
        )
    })?;
    if let Some(repo) = repository_containing(&parent) {
        return Err(format!(
            "`{}` is inside the repository at `{}`; keep the private key outside every \
             repository, where it cannot be committed",
            path.display(),
            repo.display()
        ));
    }
    let mut seed = [0; 32];
    getrandom::fill(&mut seed).map_err(|e| format!("cannot draw random bytes: {e}"))?;
    let key = SigningKey::from_bytes(&seed);
    let mut options = fs::OpenOptions::new();
    options.write(true).create_new(true);
    #[cfg(unix)]
    std::os::unix::fs::OpenOptionsExt::mode(&mut options, 0o600);
    let mut file = options.open(path).map_err(|e| match e.kind() {
        io::ErrorKind::AlreadyExists => format!(
            "`{}` exists already; keygen never overwrites a key",
            path.display()
        ),
        _ => format!("cannot create `{}`: {e}", path.display()),
    })?;
    file.write_all(format!("{KEY_HEADER}\n{}\n", hex(&seed)).as_bytes())
        .and_then(|()| file.sync_all())
        .map_err(|e| format!("cannot write `{}`: {e}", path.display()))?;
    seed.fill(0);
    eprintln!(
        "wrote the private key to `{}`; keep it there, back it up offline, and never share it",
        path.display()
    );
    eprintln!("the public key, for `RELEASE_KEYS` in crates/folio/src/toolchain.rs:");
    println!("{}", rust_key(&key.verifying_key()));
    Ok(())
}

/// The Git repository, or this tool's workspace, that holds a directory,
/// if any. The directory is canonical.
fn repository_containing(dir: &Path) -> Option<PathBuf> {
    if let Ok(root) = workspace_root().canonicalize()
        && dir.starts_with(&root)
    {
        return Some(root);
    }
    dir.ancestors()
        .find(|a| a.join(".git").exists())
        .map(Path::to_owned)
}

/// Reads a private key file.
fn read_key(path: &Path) -> Result<SigningKey, String> {
    let text = fs::read_to_string(path)
        .map_err(|e| format!("cannot read the key `{}`: {e}", path.display()))?;
    let invalid = || format!("`{}` is not a Folio release key", path.display());
    let mut lines = text.lines();
    if lines.next() != Some(KEY_HEADER) {
        return Err(invalid());
    }
    let seed = lines.next().and_then(unhex).ok_or_else(invalid)?;
    let seed: [u8; 32] = seed.try_into().map_err(|_| invalid())?;
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        if let Ok(meta) = fs::metadata(path)
            && meta.permissions().mode() & 0o077 != 0
        {
            eprintln!(
                "warning: other users can read `{}`; `chmod 600` it",
                path.display()
            );
        }
    }
    Ok(SigningKey::from_bytes(&seed))
}

/// A public key as an entry of `RELEASE_KEYS`.
fn rust_key(key: &VerifyingKey) -> String {
    let bytes: Vec<_> = key
        .as_bytes()
        .iter()
        .map(|b| format!("0x{b:02x}"))
        .collect();
    format!("[{}],", bytes.join(", "))
}

/// The path on the channel that a release file's signature signs.
fn channel_path(file: &Path, version: &Version) -> Result<String, String> {
    let name = file_name(file)?;
    if name == CHANNEL_FILE {
        // Signed under its name, not under the path of its latest copy.
        return Ok(CHANNEL_FILE.to_owned());
    }
    if TARGETS.iter().any(|(_, asset)| *asset == name) {
        return Ok(format!("download/v{version}/{name}"));
    }
    // Studio's installers of this version (`artifactName` in
    // studio/electron-builder.yml), which an installed Studio checks
    // before it installs one (#1541).
    // The system follows the version, so `0.1.0-rc.1`'s installers are
    // not signed as 0.1.0's.
    let studio = format!("folio-studio-{version}-");
    if name.strip_prefix(&studio).is_some_and(|rest| {
        ["linux-", "win-", "mac-"]
            .iter()
            .any(|os| rest.starts_with(os))
    }) && [".AppImage", ".deb", ".exe", ".dmg", ".zip"]
        .iter()
        .any(|ext| name.ends_with(ext))
    {
        return Ok(format!("download/v{version}/{name}"));
    }
    Err(format!(
        "`{}` is not a release file: sign `{CHANNEL_FILE}`, the binaries named by `asset-name` \
         and Studio's installers of this version",
        file.display()
    ))
}

fn sign(key: &Path, version: &Version, untrusted: bool, files: &[PathBuf]) -> Result<(), String> {
    let binaries = files
        .iter()
        .any(|f| f.file_name().is_some_and(|n| n != CHANNEL_FILE));
    if binaries && version.to_string() != folio::VERSION {
        return Err(format!(
            "`--version {version}` is not the version of this checkout, {}; build, sign and \
             publish a release from its own commit",
            folio::VERSION
        ));
    }
    let key = read_key(key)?;
    let public = key.verifying_key();
    if !untrusted && !toolchain::RELEASE_KEYS.contains(public.as_bytes()) {
        return Err(
            "this key is not in `RELEASE_KEYS` of the checkout this tool is built from, so the \
             release would not install; add its public half first (`public-key`), or pass \
             `--allow-untrusted-key` for a rehearsal"
                .into(),
        );
    }
    // Every file is checked before any is signed.
    let mut jobs = Vec::new();
    for file in files {
        let path = channel_path(file, version)?;
        let bytes = read(file)?;
        if path == CHANNEL_FILE {
            let text = std::str::from_utf8(&bytes).map_err(|e| e.to_string());
            text.and_then(ChannelInfo::parse)
                .map_err(|e| format!("`{}` is not a valid channel.toml: {e}", file.display()))?;
        }
        let sig = sig_path(file);
        if sig.exists() {
            return Err(format!(
                "`{}` exists already; delete it to sign again",
                sig.display()
            ));
        }
        jobs.push((file, path, bytes, sig));
    }
    // Every signature is written to a temporary file first, and they are
    // moved into place together, so that a failure leaves no `.sig` behind.
    let mut written: Vec<(PathBuf, PathBuf)> = Vec::new();
    let result = (|| {
        for (file, path, bytes, sig) in &jobs {
            let signature = key.sign(&toolchain::signed_message(path, bytes)).to_bytes();
            let text = format!("{}\n", hex(&signature));
            toolchain::verify(&[public], path, bytes, text.as_bytes())
                .map_err(|e| e.to_string())?;
            let mut temporary = sig.as_os_str().to_owned();
            temporary.push(format!(".{}.tmp", std::process::id()));
            let temporary = PathBuf::from(temporary);
            let write = fs::OpenOptions::new()
                .write(true)
                .create_new(true)
                .open(&temporary)
                .and_then(|mut f| {
                    f.write_all(text.as_bytes())?;
                    f.sync_all()
                })
                .map_err(|e| format!("cannot write `{}`: {e}", temporary.display()));
            // Recorded before the result is checked, so that the file of a
            // failed write is removed too.
            if write.is_ok() || temporary.exists() {
                written.push((temporary, sig.clone()));
            }
            write?;
            eprintln!("signed `{}` as {path}", file.display());
        }
        Ok(())
    })();
    if let Err(e) = result {
        for (temporary, _) in &written {
            let _ = fs::remove_file(temporary);
        }
        return Err(e);
    }
    for (i, (temporary, sig)) in written.iter().enumerate() {
        if let Err(e) = fs::rename(temporary, sig) {
            // Undo: no signature of this run stays.
            for (_, done) in &written[..i] {
                let _ = fs::remove_file(done);
            }
            for (left, _) in &written[i..] {
                let _ = fs::remove_file(left);
            }
            return Err(format!("cannot write `{}`: {e}", sig.display()));
        }
    }
    Ok(())
}

fn verify(public: Option<&str>, version: &Version, files: &[PathBuf]) -> Result<(), String> {
    let keys = match public {
        Some(hex) => {
            let bytes: [u8; 32] = unhex(hex)
                .and_then(|b| b.try_into().ok())
                .ok_or("`--public-key` takes 64 hexadecimal digits")?;
            vec![VerifyingKey::from_bytes(&bytes).map_err(|_| "not an Ed25519 public key")?]
        }
        None => {
            if toolchain::RELEASE_KEYS.is_empty() {
                return Err("`RELEASE_KEYS` is empty; pass `--public-key`".into());
            }
            toolchain::RELEASE_KEYS
                .iter()
                .map(VerifyingKey::from_bytes)
                .collect::<Result<_, _>>()
                .map_err(|_| "a key in `RELEASE_KEYS` is invalid")?
        }
    };
    for file in files {
        let path = channel_path(file, version)?;
        let bytes = read(file)?;
        let signature = read(&sig_path(file))?;
        toolchain::verify(&keys, &path, &bytes, &signature).map_err(|e| e.to_string())?;
        eprintln!("`{}` verifies as {path}", file.display());
    }
    Ok(())
}

/// What the channel has published as its `channel.toml`.
enum Published {
    /// Nothing: the channel answers that there is no such file.
    Nothing,
    /// A file with this serial.
    Serial(u64),
    /// It cannot be told, for this reason.
    Unknown(String),
}

/// Downloads the `channel.toml` that a channel publishes, as `folio
/// toolchain install` does, and reads its serial. Its signature is not
/// checked: the serial only guards against going down.
fn published(url: &str) -> Published {
    use toolchain::Fetch as _;
    let url = format!(
        "{}/{}",
        url.trim_end_matches('/'),
        toolchain::Channel::info_path()
    );
    match toolchain::Curl.fetch(&url) {
        Ok(bytes) => match std::str::from_utf8(&bytes)
            .map_err(|e| e.to_string())
            .and_then(ChannelInfo::parse)
        {
            Ok(info) => Published::Serial(info.serial),
            Err(e) => {
                Published::Unknown(format!("{url} is not a channel.toml this tool reads: {e}"))
            }
        },
        // `curl --fail` reports an HTTP 404 so, and a missing local file
        // with "Couldn't open file".
        Err(e) if e.contains("error: 404") || e.contains("Couldn't open file") => {
            Published::Nothing
        }
        Err(e) => Published::Unknown(format!("cannot download {url}: {e}")),
    }
}

fn channel(
    previous: Option<&Path>,
    floor: &Version,
    out: &Path,
    published: &Published,
) -> Result<(), String> {
    let serial = match previous {
        None if Version::parse(folio::VERSION).is_ok_and(|v| v > FIRST_RELEASE) => {
            return Err(format!(
                "`--first` is for release {FIRST_RELEASE}; this checkout is {}, which comes \
                 after it, so a channel.toml is published: pass it as `--previous`",
                folio::VERSION
            ));
        }
        None => match published {
            Published::Nothing => 1,
            Published::Serial(serial) => {
                return Err(format!(
                    "the channel publishes a channel.toml already (serial {serial}); pass it as \
                     `--previous` instead of `--first`"
                ));
            }
            Published::Unknown(why) => {
                return Err(format!(
                    "cannot tell whether the channel publishes a channel.toml already, so \
                     `--first` could lower its serial: {why}"
                ));
            }
        },
        Some(path) => {
            let text = fs::read_to_string(path)
                .map_err(|e| format!("cannot read `{}`: {e}", path.display()))?;
            let info = ChannelInfo::parse(&text).map_err(|e| {
                format!(
                    "`{}` is not a channel.toml this tool reads: {e}",
                    path.display()
                )
            })?;
            if *floor < info.security_fixes_from {
                return Err(format!(
                    "`--security-fixes-from {floor}` is below the {} that `{}` gives; it never \
                     goes down",
                    info.security_fixes_from,
                    path.display()
                ));
            }
            match published {
                Published::Serial(serial) if *serial > info.serial => {
                    return Err(format!(
                        "`{}` is serial {}, but the channel publishes serial {serial}; start \
                         from the published one",
                        path.display(),
                        info.serial
                    ));
                }
                Published::Unknown(why) => {
                    return Err(format!(
                        "cannot check that `{}` is the channel.toml published last, so the new \
                         serial could be at or below the published one: {why}",
                        path.display()
                    ));
                }
                Published::Nothing => {
                    return Err(format!(
                        "the channel's latest release has no channel.toml, so `{}` cannot be \
                         checked against it; put the last published channel.toml back in the \
                         latest release first",
                        path.display()
                    ));
                }
                Published::Serial(_) => {}
            }
            info.serial
                .checked_add(1)
                .ok_or("the previous serial is the largest there is")?
        }
    };
    let text = format!(
        "version = {}\nserial = {serial}\nsecurity-fixes-from = \"{floor}\"\n",
        ChannelInfo::FORMAT
    );
    debug_assert_eq!(ChannelInfo::parse(&text).map(|i| i.serial), Ok(serial));
    fs::OpenOptions::new()
        .write(true)
        .create_new(true)
        .open(out)
        .and_then(|mut f| f.write_all(text.as_bytes()))
        .map_err(|e| format!("cannot create `{}`: {e}", out.display()))?;
    eprintln!("wrote `{}`: serial {serial}", out.display());
    Ok(())
}

fn sig_path(file: &Path) -> PathBuf {
    let mut name = file.as_os_str().to_owned();
    name.push(".sig");
    PathBuf::from(name)
}

fn file_name(file: &Path) -> Result<&str, String> {
    file.file_name()
        .and_then(|n| n.to_str())
        .ok_or_else(|| format!("`{}` has no file name", file.display()))
}

fn read(file: &Path) -> Result<Vec<u8>, String> {
    fs::read(file).map_err(|e| format!("cannot read `{}`: {e}", file.display()))
}

fn hex(bytes: &[u8]) -> String {
    bytes.iter().map(|b| format!("{b:02x}")).collect()
}

fn unhex(text: &str) -> Option<Vec<u8>> {
    let text = text.trim();
    if !text.bytes().all(|b| b.is_ascii_hexdigit()) || !text.len().is_multiple_of(2) {
        return None;
    }
    (0..text.len())
        .step_by(2)
        .map(|i| u8::from_str_radix(&text[i..i + 2], 16).ok())
        .collect()
}
