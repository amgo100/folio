//! The release tool (docs/release.md): the key it makes stays out of
//! repositories and is never overwritten or printed, `channel.toml` serials
//! only go up, and a release it signs installs with `folio toolchain
//! install`'s code against a local channel.
//!
//! Every key here is made by the test in a temporary directory, which is
//! deleted with it.

use std::fs;
use std::path::{Path, PathBuf};
use std::process::{Command, Output};

use folio::toolchain::{self, Channel, Fetch, Toolchains};
use semver::Version;

fn tool(args: &[&str]) -> Output {
    Command::new(env!("CARGO_BIN_EXE_folio-release"))
        .args(args)
        .output()
        .unwrap()
}

fn stdout(output: &Output) -> String {
    String::from_utf8_lossy(&output.stdout).into_owned()
}

fn stderr(output: &Output) -> String {
    String::from_utf8_lossy(&output.stderr).into_owned()
}

fn path(p: &Path) -> &str {
    p.to_str().unwrap()
}

/// Makes a key in `dir` and returns its file and its public half.
fn keygen(dir: &Path) -> (PathBuf, [u8; 32]) {
    let key = dir.join("release.key");
    let output = tool(&["keygen", path(&key)]);
    assert!(output.status.success(), "{}", stderr(&output));
    (key, parse_public(&stdout(&output)))
}

/// Reads a public key printed as an entry of `RELEASE_KEYS`.
fn parse_public(text: &str) -> [u8; 32] {
    let inner = text
        .trim()
        .strip_prefix('[')
        .and_then(|t| t.strip_suffix("],"))
        .unwrap_or_else(|| panic!("not a `RELEASE_KEYS` entry: {text}"));
    let bytes: Vec<u8> = inner
        .split(", ")
        .map(|b| u8::from_str_radix(b.strip_prefix("0x").unwrap(), 16).unwrap())
        .collect();
    bytes.try_into().unwrap()
}

#[test]
fn keygen_prints_only_the_public_key() {
    let dir = tempfile::tempdir().unwrap();
    let (key, public) = keygen(dir.path());
    let text = fs::read_to_string(&key).unwrap();
    let private = text.lines().nth(1).unwrap();
    assert_eq!(private.len(), 64);
    let output = tool(&["public-key", path(&key)]);
    assert!(output.status.success(), "{}", stderr(&output));
    assert_eq!(parse_public(&stdout(&output)), public);
    assert!(!stdout(&output).contains(private) && !stderr(&output).contains(private));
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let mode = fs::metadata(&key).unwrap().permissions().mode();
        assert_eq!(mode & 0o777, 0o600, "only the owner reads the key");
    }
}

#[test]
fn keygen_never_overwrites() {
    let dir = tempfile::tempdir().unwrap();
    let (key, _) = keygen(dir.path());
    let before = fs::read(&key).unwrap();
    let output = tool(&["keygen", path(&key)]);
    assert!(!output.status.success());
    assert!(
        stderr(&output).contains("never overwrites"),
        "{}",
        stderr(&output)
    );
    assert_eq!(fs::read(&key).unwrap(), before);
}

#[test]
fn keygen_refuses_repositories() {
    // A Git repository anywhere above the file.
    let dir = tempfile::tempdir().unwrap();
    fs::create_dir(dir.path().join(".git")).unwrap();
    fs::create_dir(dir.path().join("keys")).unwrap();
    let key = dir.path().join("keys/release.key");
    let output = tool(&["keygen", path(&key)]);
    assert!(!output.status.success());
    assert!(
        stderr(&output).contains("inside the repository"),
        "{}",
        stderr(&output)
    );
    assert!(!key.exists());

    // This tool's own workspace.
    let inside = tempfile::tempdir_in(env!("CARGO_MANIFEST_DIR")).unwrap();
    let key = inside.path().join("release.key");
    let output = tool(&["keygen", path(&key)]);
    assert!(!output.status.success());
    assert!(
        stderr(&output).contains("inside the repository"),
        "{}",
        stderr(&output)
    );
    assert!(!key.exists());
}

/// A channel that publishes nothing yet, as a `file://` URL.
fn empty_channel(dir: &Path) -> String {
    let site = dir.join("site");
    fs::create_dir_all(&site).unwrap();
    format!("file://{}", site.display())
}

#[test]
fn channel_serials_go_up() {
    let dir = tempfile::tempdir().unwrap();
    let url = empty_channel(dir.path());
    let first = dir.path().join("first.toml");
    let output = tool(&[
        "channel",
        "--first",
        "--security-fixes-from",
        "0.1.0",
        "--out",
        path(&first),
        "--channel-url",
        &url,
    ]);
    assert!(output.status.success(), "{}", stderr(&output));
    let info = toolchain::ChannelInfo::parse(&fs::read_to_string(&first).unwrap()).unwrap();
    assert_eq!(info.serial, 1);
    assert_eq!(info.security_fixes_from, Version::new(0, 1, 0));

    // Published, as the next release finds it.
    let site = PathBuf::from(url.strip_prefix("file://").unwrap());
    let latest = site.join(Channel::info_path());
    fs::create_dir_all(latest.parent().unwrap()).unwrap();
    fs::copy(&first, &latest).unwrap();

    let second = dir.path().join("second.toml");
    let next = |out: &Path, floor: &str| {
        tool(&[
            "channel",
            "--previous",
            path(&first),
            "--security-fixes-from",
            floor,
            "--out",
            path(out),
            "--channel-url",
            &url,
        ])
    };
    let output = next(&second, "0.2.0");
    assert!(output.status.success(), "{}", stderr(&output));
    let info = toolchain::ChannelInfo::parse(&fs::read_to_string(&second).unwrap()).unwrap();
    assert_eq!(info.serial, 2);

    // The output is never overwritten.
    let output = next(&second, "0.2.0");
    assert!(!output.status.success());
    // `security-fixes-from` never goes down.
    let lower = dir.path().join("lower.toml");
    let output = next(&lower, "0.0.9");
    assert!(!output.status.success());
    assert!(
        stderr(&output).contains("never goes down"),
        "{}",
        stderr(&output)
    );
    assert!(!lower.exists());
    // Either the previous file or `--first`.
    let output = tool(&[
        "channel",
        "--security-fixes-from",
        "0.1.0",
        "--out",
        path(&lower),
    ]);
    assert!(!output.status.success());

    // Once the channel publishes serial 2, `--first` and the older first
    // file are refused.
    fs::copy(&second, &latest).unwrap();
    let again = dir.path().join("again.toml");
    let first_again = |url: &str| {
        tool(&[
            "channel",
            "--first",
            "--security-fixes-from",
            "0.1.0",
            "--out",
            path(&again),
            "--channel-url",
            url,
        ])
    };
    let output = first_again(&url);
    assert!(!output.status.success());
    assert!(
        stderr(&output).contains("instead of `--first`"),
        "{}",
        stderr(&output)
    );
    let output = next(&again, "0.2.0");
    assert!(!output.status.success());
    assert!(
        stderr(&output).contains("publishes serial 2"),
        "{}",
        stderr(&output)
    );
    // Nor is anything written when the channel cannot be read.
    let output = first_again("ftp://example.org");
    assert!(!output.status.success());
    assert!(
        stderr(&output).contains("cannot tell"),
        "{}",
        stderr(&output)
    );
    let output = tool(&[
        "channel",
        "--previous",
        path(&second),
        "--security-fixes-from",
        "0.2.0",
        "--out",
        path(&again),
        "--channel-url",
        "ftp://example.org",
    ]);
    assert!(!output.status.success());
    assert!(
        stderr(&output).contains("cannot check"),
        "{}",
        stderr(&output)
    );
    // Nor when the latest release has lost its channel.toml.
    fs::remove_file(&latest).unwrap();
    let output = next(&again, "0.2.0");
    assert!(!output.status.success());
    assert!(
        stderr(&output).contains("has no channel.toml"),
        "{}",
        stderr(&output)
    );
    assert!(!again.exists());
}

#[test]
fn asset_names_are_what_install_looks_for() {
    for (target, name) in [
        ("x86_64-unknown-linux-gnu", "folio-x86_64-linux"),
        ("x86_64-pc-windows-gnu", "folio-x86_64-windows.exe"),
        ("aarch64-apple-darwin", "folio-aarch64-macos"),
    ] {
        let output = tool(&["asset-name", target]);
        assert!(output.status.success(), "{}", stderr(&output));
        assert_eq!(stdout(&output).trim(), name);
    }
    if let Some(host) = host_target() {
        let output = tool(&["asset-name", host]);
        assert_eq!(stdout(&output).trim(), toolchain::asset_name());
    }
    assert!(
        !tool(&["asset-name", "riscv64gc-unknown-linux-gnu"])
            .status
            .success()
    );
}

/// The addon's licences (scripts/addon/) are collected for any target, from
/// what `folio-node` links, which the binary does not: napi-rs.
#[test]
fn licences_cover_the_addon() {
    let dir = tempfile::tempdir().unwrap();
    let addon = dir.path().join("addon.txt");
    let output = tool(&[
        "licences",
        "--package",
        "folio-node",
        "--target",
        "x86_64-pc-windows-msvc",
        "--out",
        path(&addon),
    ]);
    assert!(output.status.success(), "{}", stderr(&output));
    let text = fs::read_to_string(&addon).unwrap();
    assert!(text.starts_with("Third-party licences of the Folio addon for x86_64-pc-windows-msvc"));
    assert!(text.contains("\nnapi "), "the addon links napi-rs");

    let binary = dir.path().join("binary.txt");
    let output = tool(&[
        "licences",
        "--target",
        "x86_64-unknown-linux-gnu",
        "--out",
        path(&binary),
    ]);
    assert!(output.status.success(), "{}", stderr(&output));
    assert!(!fs::read_to_string(&binary).unwrap().contains("\nnapi "));

    // The binary of a pre-release for Windows is not on the channel
    // (scripts/release/build-windows.ps1).
    let output = tool(&[
        "licences",
        "--target",
        "x86_64-pc-windows-msvc",
        "--out",
        path(&binary),
    ]);
    assert!(output.status.success(), "{}", stderr(&output));

    // Otherwise it is built only for release targets, and no other package.
    for args in [
        [
            "--package",
            "folio-cli",
            "--target",
            "aarch64-pc-windows-msvc",
        ],
        [
            "--package",
            "folio-core",
            "--target",
            "x86_64-unknown-linux-gnu",
        ],
    ] {
        let mut all = vec!["licences"];
        all.extend(args);
        all.extend(["--out", path(&binary)]);
        assert!(!tool(&all).status.success(), "{args:?} is refused");
    }
}

/// The release target this test runs on, if it is one.
fn host_target() -> Option<&'static str> {
    if cfg!(all(
        target_os = "linux",
        target_arch = "x86_64",
        target_env = "gnu"
    )) {
        Some("x86_64-unknown-linux-gnu")
    } else if cfg!(all(
        target_os = "windows",
        target_arch = "x86_64",
        target_env = "gnu"
    )) {
        Some("x86_64-pc-windows-gnu")
    } else if cfg!(all(target_os = "macos", target_arch = "aarch64")) {
        Some("aarch64-apple-darwin")
    } else {
        None
    }
}

#[test]
fn sign_checks_before_signing() {
    let dir = tempfile::tempdir().unwrap();
    let (key, public) = keygen(dir.path());
    let binary = dir.path().join("folio-x86_64-linux");
    fs::write(&binary, b"binary").unwrap();
    let sign = |extra: &[&str], files: &[&Path]| {
        let mut args = vec!["sign", "--key", path(&key), "--version", folio::VERSION];
        args.extend_from_slice(extra);
        args.extend(files.iter().map(|f| path(f)));
        tool(&args)
    };

    // Only the checkout's own version is signed.
    let output = tool(&[
        "sign",
        "--key",
        path(&key),
        "--version",
        "99.0.0",
        "--allow-untrusted-key",
        path(&binary),
    ]);
    assert!(!output.status.success());
    assert!(
        stderr(&output).contains("not the version of this checkout"),
        "{}",
        stderr(&output)
    );

    // channel.toml alone names no version, so it is signed whatever the
    // checkout's version.
    let channel = dir.path().join("channel.toml");
    fs::write(
        &channel,
        "version = 1\nserial = 3\nsecurity-fixes-from = \"0.1.0\"\n",
    )
    .unwrap();
    let output = tool(&[
        "sign",
        "--key",
        path(&key),
        "--version",
        "99.0.0",
        "--allow-untrusted-key",
        path(&channel),
    ]);
    assert!(output.status.success(), "{}", stderr(&output));
    fs::remove_file(dir.path().join("channel.toml.sig")).unwrap();

    // A key that the compiler does not trust signs only on request.
    let output = sign(&[], &[&binary]);
    assert!(!output.status.success());
    assert!(
        stderr(&output).contains("RELEASE_KEYS"),
        "{}",
        stderr(&output)
    );
    assert!(!dir.path().join("folio-x86_64-linux.sig").exists());

    // A file that is not a release file, or an invalid channel.toml, stops
    // the whole run before anything is signed.
    let other = dir.path().join("folio.exe");
    fs::write(&other, b"other").unwrap();
    let output = sign(&["--allow-untrusted-key"], &[&binary, &other]);
    assert!(!output.status.success());
    assert!(
        stderr(&output).contains("not a release file"),
        "{}",
        stderr(&output)
    );
    let channel = dir.path().join("channel.toml");
    fs::write(&channel, "version = 1\n").unwrap();
    let output = sign(&["--allow-untrusted-key"], &[&binary, &channel]);
    assert!(!output.status.success());
    assert!(
        stderr(&output).contains("not a valid channel.toml"),
        "{}",
        stderr(&output)
    );
    assert!(!dir.path().join("folio-x86_64-linux.sig").exists());

    // Studio's installers of this version are release files too (#1541),
    // signed under their path on the channel; another version's are not.
    let studio = dir.path().join(format!(
        "folio-studio-{}-linux-x86_64.AppImage",
        folio::VERSION
    ));
    fs::write(&studio, b"studio").unwrap();
    let output = sign(&["--allow-untrusted-key"], &[&studio]);
    assert!(output.status.success(), "{}", stderr(&output));
    let hex: String = public.iter().map(|b| format!("{b:02x}")).collect();
    let output = tool(&[
        "verify",
        "--public-key",
        &hex,
        "--version",
        folio::VERSION,
        path(&studio),
    ]);
    assert!(output.status.success(), "{}", stderr(&output));
    for other in [
        "folio-studio-0.0.1-linux-x86_64.AppImage".to_owned(),
        format!("folio-studio-{}-rc.1-linux-x86_64.AppImage", folio::VERSION),
    ] {
        let other = dir.path().join(other);
        fs::write(&other, b"studio").unwrap();
        let output = sign(&["--allow-untrusted-key"], &[&other]);
        assert!(!output.status.success());
        assert!(
            stderr(&output).contains("not a release file"),
            "{}",
            stderr(&output)
        );
    }

    // A signature is never overwritten.
    let output = sign(&["--allow-untrusted-key"], &[&binary]);
    assert!(output.status.success(), "{}", stderr(&output));
    let output = sign(&["--allow-untrusted-key"], &[&binary]);
    assert!(!output.status.success());
    assert!(
        stderr(&output).contains("exists already"),
        "{}",
        stderr(&output)
    );
}

/// Reads `file://` URLs without `curl`.
struct Local;

impl Fetch for Local {
    fn fetch(&self, url: &str) -> Result<Vec<u8>, String> {
        let path = url.strip_prefix("file://").ok_or("not a file URL")?;
        fs::read(path).map_err(|e| e.to_string())
    }
}

/// A release made with the tool installs with the code of `folio
/// toolchain install`, from a channel laid out as GitHub releases are.
#[test]
fn a_signed_release_installs() {
    let Some(host) = host_target() else { return };
    let keys = tempfile::tempdir().unwrap();
    let (key, public) = keygen(keys.path());

    let release = tempfile::tempdir().unwrap();
    let dir = release.path();
    let asset = stdout(&tool(&["asset-name", host])).trim().to_owned();
    let binary = dir.join(&asset);
    fs::write(&binary, b"the compiler").unwrap();
    let channel_toml = dir.join("channel.toml");
    let output = tool(&[
        "channel",
        "--first",
        "--security-fixes-from",
        "0.1.0",
        "--out",
        path(&channel_toml),
        "--channel-url",
        &empty_channel(keys.path()),
    ]);
    assert!(output.status.success(), "{}", stderr(&output));
    let output = tool(&[
        "sign",
        "--key",
        path(&key),
        "--version",
        folio::VERSION,
        "--allow-untrusted-key",
        path(&channel_toml),
        path(&binary),
    ]);
    assert!(output.status.success(), "{}", stderr(&output));
    let hex: String = public.iter().map(|b| format!("{b:02x}")).collect();
    let output = tool(&[
        "verify",
        "--public-key",
        &hex,
        "--version",
        folio::VERSION,
        path(&channel_toml),
        path(&binary),
    ]);
    assert!(output.status.success(), "{}", stderr(&output));
    // A binary signed for one version does not verify as another.
    let output = tool(&[
        "verify",
        "--public-key",
        &hex,
        "--version",
        "99.0.0",
        path(&binary),
    ]);
    assert!(!output.status.success());

    // The channel: binaries under their version's tag, channel.toml in the
    // latest release.
    let site = tempfile::tempdir().unwrap();
    let version = Version::parse(folio::VERSION).unwrap();
    for (file, at) in [
        (binary, Channel::binary_path(&version)),
        (channel_toml, Channel::info_path()),
    ] {
        let to = site.path().join(&at);
        fs::create_dir_all(to.parent().unwrap()).unwrap();
        fs::copy(&file, &to).unwrap();
        fs::copy(
            format!("{}.sig", file.display()),
            format!("{}.sig", to.display()),
        )
        .unwrap();
    }
    let url = format!("file://{}", site.path().display());
    let channel = Channel::new(&url, &[public]).unwrap();
    let cache = tempfile::tempdir().unwrap();
    let toolchains = Toolchains::new(cache.path());
    let installed = toolchain::install(&version, &channel, &Local, &toolchains).unwrap();
    assert!(!installed.already);
    assert_eq!(installed.info.unwrap().serial, 1);
    assert_eq!(fs::read(&installed.path).unwrap(), b"the compiler");

    // A key the channel does not trust installs nothing.
    let others = keys.path().join("other");
    fs::create_dir(&others).unwrap();
    let (_, other) = keygen(&others);
    let channel = Channel::new(&url, &[other]).unwrap();
    let cache = tempfile::tempdir().unwrap();
    let toolchains = Toolchains::new(cache.path());
    assert!(toolchain::install(&version, &channel, &Local, &toolchains).is_err());
}

/// Installs a release directory made by the scripts, as the rehearsal in
/// docs/release.md does: `FOLIO_REHEARSAL_DIR` names the directory,
/// `FOLIO_REHEARSAL_PUBLIC_KEY` the public key (64 hexadecimal digits) and
/// `FOLIO_REHEARSAL_VERSION` the version. Downloads through `curl` from a
/// `file://` channel, as `folio toolchain install` does, then runs the
/// installed binary. Skipped unless the directory is named.
#[test]
fn a_rehearsed_release_installs() {
    let Ok(dir) = std::env::var("FOLIO_REHEARSAL_DIR") else {
        return;
    };
    let Some(host) = host_target() else { return };
    let dir = PathBuf::from(dir);
    let hex = std::env::var("FOLIO_REHEARSAL_PUBLIC_KEY").unwrap();
    let public: [u8; 32] = (0..32)
        .map(|i| u8::from_str_radix(&hex[2 * i..2 * i + 2], 16).unwrap())
        .collect::<Vec<_>>()
        .try_into()
        .unwrap();
    let version = Version::parse(&std::env::var("FOLIO_REHEARSAL_VERSION").unwrap()).unwrap();
    let asset = stdout(&tool(&["asset-name", host])).trim().to_owned();

    let site = tempfile::tempdir().unwrap();
    for (name, at) in [
        (asset.as_str(), Channel::binary_path(&version)),
        ("channel.toml", Channel::info_path()),
    ] {
        let to = site.path().join(&at);
        fs::create_dir_all(to.parent().unwrap()).unwrap();
        for suffix in ["", ".sig"] {
            fs::copy(
                dir.join(format!("{name}{suffix}")),
                format!("{}{suffix}", to.display()),
            )
            .unwrap();
        }
    }
    let url = format!("file://{}", site.path().display());
    let channel = Channel::new(&url, &[public]).unwrap();
    let cache = tempfile::tempdir().unwrap();
    let toolchains = Toolchains::new(cache.path());
    let installed = toolchain::install(&version, &channel, &toolchain::Curl, &toolchains).unwrap();
    assert!(!installed.already);
    let output = Command::new(&installed.path)
        .arg("--version")
        .output()
        .unwrap();
    assert!(output.status.success(), "{}", stderr(&output));
    // With its commit, where the checkout was clean.
    let said = stdout(&output);
    let said = said.trim();
    let commit = said
        .strip_prefix(&format!("folio {version}"))
        .unwrap_or_else(|| panic!("{said}"));
    assert!(
        commit.is_empty()
            || commit
                .strip_prefix(" (")
                .and_then(|c| c.strip_suffix(')'))
                .is_some_and(|c| c.len() == 12 && c.bytes().all(|b| b.is_ascii_hexdigit())),
        "{said}"
    );
}
