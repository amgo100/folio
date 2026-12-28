# Releasing Folio

> **Releases are paused** (decision D-75-6, SPEC §14.3). Development stays
> private, Release 0.1 is not cut, and no release key exists. This
> checklist and the tools it names stay in the tree, and apply when
> releases resume. While releases are paused, `README.md`,
> `CHANGELOG.md` and `docs/guide/getting-started.md` describe only
> building from source, so before the first release, restore their
> download instructions: the binary for each platform, the Linux glibc
> floor (D-544-1), opening an unsigned binary on Windows (SmartScreen)
> and Linux (`chmod +x`), and `SHA256SUMS`; and turn `CHANGELOG.md`'s
> "Unreleased" heading into the version and its date.

The checklist for publishing a release, in the order the maintainer runs
it. A release is a GitHub release of this repository: one `folio` binary per
platform, each with its signature, and the channel's `channel.toml`, which
`folio toolchain install` reads (SPEC §14.3). Nothing goes to crates.io or
npm (SPEC §16.1).

Who does what (decisions D-75-3, D-75-4 and D-75-5):

- The **release key**'s private half lives only on the maintainer's Mac. The
  maintainer signs every release by hand; nobody else signs, and no cloud
  session, agent or CI ever sees the key.
- The **Linux and Windows** binaries are built in a Claude Code cloud
  session. Release 0.1 has no macOS binary (D-75-5); see
  [Adding macOS back](#adding-macos-back). Hosted CI builds no
  release, and there is no Windows code signing.

The tools are in `scripts/release/`, thin wrappers around `folio-release`
(`crates/folio-release`), which builds from the checkout:

| Script | What it does |
| --- | --- |
| `keygen.sh <key-file>` | Makes the release key. Writes the private half to a new file, which must be outside every repository and is never overwritten, and prints the public half as a `RELEASE_KEYS` entry. |
| `build-linux-windows.sh <version>` | Builds `folio-x86_64-linux` and `folio-x86_64-windows.exe` (Linux only). |
| `build-macos.sh <version>` | Builds `folio-aarch64-macos` (macOS only). Not used for 0.1. |
| `channel.sh <previous \| --first> <security-fixes-from> <out>` | Writes the next `channel.toml`, with a serial one above the last published one. |
| `sign.sh <key-file> <version> <dir>` | Writes the `.sig` of `channel.toml` and of each binary in a release directory, checks them, and writes `SHA256SUMS`. |
| `set-version.sh <version>` | Gives the workspace another version, with what pins it. |
| `build-windows.ps1` | Builds `folio.exe` and Studio's installer on Windows, for a pre-release. |
| `tool.sh <command>` | Runs `folio-release` itself: `public-key`, `verify`, `hash`, `asset-name`, `licences`. |

Each build writes into `target/release-dist/v<version>/` by default, with
`LICENSE`, `NOTICE` and the third-party licences of each binary
(`THIRD-PARTY-LICENCES-<target>.txt`), and prints the SHA-256 of each
binary. Builds use `cargo build --release --locked` from a clean checkout
of the release commit, in `target/release-dist/build`; delete that
directory afterwards, as it is large.

## A pre-release for Windows

A pre-release, such as `0.1.0-alpha.1`, is for people the maintainer gives
it to. It has no signature, is not on the release channel and is no
GitHub release, so none of the steps below apply to it. **Building one
publishes nothing**; how its files reach someone is the maintainer's
choice each time.

1. Set the version in a pull request:
   `scripts/release/set-version.sh 0.1.0-alpha.2`, which changes the
   workspace, the lockfiles and the projects that pin the running compiler.
   Every build given to someone has a version of its own.
2. On Windows, from a clean checkout of the merge commit:

   ```powershell
   scripts\release\build-windows.ps1
   ```

   It builds `folio.exe` and Studio's installer from that commit, fully
   optimised, checks that both run without Microsoft's redistributable C
   runtime, that `folio.exe` builds a new exam and that `folio present`
   presents a deck in Microsoft Edge, and writes them to
   `target\windows-dist\<version>-<commit>\` with `SHA256SUMS`. It needs
   Git, Node.js 22 and Rust with the Visual Studio C++ build tools, or what
   `docs/addon.md` sets up in their place (*Without Visual Studio*).
3. The recipient installs both as `docs/guide/getting-started.md` says.

The workflow *Studio installers*, started by hand for `windows`, runs the
same script on GitHub's runner, installs Studio there, opens an exam in
it and presents a deck. It uploads nothing, so it shows that a commit builds and gives no
files. On pull requests that change the packaging it does the same with
little optimisation.

## Once: the release key

Do this once, on the Mac, before the first release. Later releases reuse
the key.

1. **Make the key**, outside the repository:

   ```bash
   mkdir -p ~/.folio-release && chmod 700 ~/.folio-release
   scripts/release/keygen.sh ~/.folio-release/release.key
   ```

   It prints one line like `[0x3b, 0x6a, …],`: the public half. It refuses
   a file inside any Git repository, so if your home directory is one (a
   dotfiles repository), choose a directory outside it, such as an
   encrypted disk image.
2. **Back up the private key** offline (for example on an encrypted USB
   stick kept apart from the Mac). Losing it means every installed Folio
   stops trusting new releases until a release that trusts a new key is
   installed by hand; leaking it means anyone can publish a release that
   installs. Never put it in the repository, a cloud session, an issue, a
   chat, a password-free cloud drive or a log.
3. **Add the public half** to `RELEASE_KEYS` in
   `crates/folio/src/toolchain.rs` through a pull request, as for any other
   change. The public half is not secret: a cloud session can make this
   change from the printed line. `scripts/release/tool.sh public-key
   ~/.folio-release/release.key` prints it again.

To rotate the key later, make a new one, release a version whose
`RELEASE_KEYS` holds both keys, signed with the old one, and drop the old
key in a later release.

## Each release

### 1. Prepare the release commit (pull request, cloud session)

1. Run `scripts/release/set-version.sh <version>`, which sets the
   workspace's version and what pins the old one (the corpus's, the guide's
   and the tests' `compiler = "…"`), and bless the determinism digests if
   they move.
2. In `CHANGELOG.md`, give the release its date and check its known
   limitations.
3. Run `scripts/check.sh` and merge the pull request as usual. The merge
   commit on `main` is the **release commit**; every build below is made
   from a clean checkout of it.

### 2. Build Linux and Windows (cloud session)

In a cloud session on the release commit:

```bash
apt-get update && apt-get install -y mingw-w64
rustup target add x86_64-pc-windows-gnu
scripts/release/build-linux-windows.sh 0.1.0
```

Note the two SHA-256 lines it prints, and the glibc version the Linux
binary needs: if it is not the one `CHANGELOG.md` and `README.md` name,
correct them before tagging. Ask the session to send you the
files of `target/release-dist/v0.1.0/`, and save them on the Mac in a
release directory, say `~/folio-release-0.1.0/`. Check that the binaries
arrived intact:

```bash
scripts/release/tool.sh hash ~/folio-release-0.1.0/folio-x86_64-*
```

The hashes must match the ones the build printed.

### 3. Write `channel.toml` (Mac)

`channel.sh` downloads the `channel.toml` that the channel publishes, and
writes nothing when it cannot. It refuses `--first` when the channel has a
`channel.toml` or the checkout is a version after 0.1.0, and refuses a
previous file older than the published one, or any previous file when the
latest release has no `channel.toml`. For the first release:

```bash
scripts/release/channel.sh --first 0.1.0 ~/folio-release-0.1.0/channel.toml
```

For every later release, start from the one published last, so that the
serial goes up, and raise `security-fixes-from` only when an older version
stops receiving fixes (it never goes down):

```bash
curl -fsSL -o /tmp/previous-channel.toml \
    https://github.com/amgo100/folio/releases/latest/download/channel.toml
scripts/release/channel.sh /tmp/previous-channel.toml 0.1.0 \
    ~/folio-release-0.2.0/channel.toml
```

### 4. Sign (Mac)

```bash
scripts/release/sign.sh ~/.folio-release/release.key 0.1.0 ~/folio-release-0.1.0
(cd ~/folio-release-0.1.0 && "$OLDPWD/scripts/release/tool.sh" verify --version 0.1.0 \
    channel.toml folio-x86_64-linux folio-x86_64-windows.exe)
```

`sign.sh` refuses a version other than the checkout's, so sign from the
checkout of the release commit; refuses a key whose public half the
checkout's `RELEASE_KEYS` does not hold, since such a release would not
install; and never overwrites a `.sig`. `verify` checks the signatures against
`RELEASE_KEYS`.

### 5. Tag and publish (Mac)

1. Tag the release commit and push the tag:

   ```bash
   git tag -a v0.1.0 -m "Folio 0.1.0" <release-commit>
   git push origin v0.1.0
   ```

2. On GitHub, create a release from the tag `v0.1.0`, titled
   "Folio 0.1.0", with the version's section of `CHANGELOG.md` as its notes.
   Upload every file of the release directory: the two binaries and
   their `.sig` files, `channel.toml` and `channel.toml.sig`,
   `SHA256SUMS`, `LICENSE`, `NOTICE` and the `THIRD-PARTY-LICENCES-*.txt`
   files.
   Add Folio Studio's installers, each with the `.sig` that
   `folio-release sign` writes for it, and the `latest*.yml` files, built
   from the same commit (`docs/studio-packaging.md`, "How a release feeds
   it"); an installed Studio refuses an update without its signature.
3. Publish it as the **latest release**, not as a pre-release or a draft:
   `folio toolchain install` reads `channel.toml` from
   `releases/latest/download/`, which skips both.

### 6. Check the release

With a `folio` built from the release commit (on the Mac, built from
source as `README.md` says; on Linux or Windows, the downloaded binary
will do), install the release into a fresh cache:

```bash
FOLIO_CACHE_DIR=$(mktemp -d) folio toolchain install 0.1.0
```

It must report the version installed. On the Mac it cannot install 0.1.0,
which has no macOS binary, so run this check on Linux or Windows. Then add a new `## Unreleased`
section to `CHANGELOG.md` and delete `target/release-dist`.

## Adding macOS back

Release 0.1 ships no macOS binary (decision D-75-5). To add one in a later
release, the tools need no change: `build-macos.sh` builds
`folio-aarch64-macos` on the Mac (with `rustup target add
aarch64-apple-darwin`) into the release directory, and `sign.sh` signs
every `folio-*` binary it finds there. Put the step back between building
Linux and Windows and writing `channel.toml`, add the file to the `verify`
example and to the release's upload list, and add macOS to the install
sections of `README.md`, `CHANGELOG.md` and `docs/guide/getting-started.md`.
Until #316 is done, macOS output is not verified byte-identical, which the
changelog says.

## Changing what the channel says between releases

To raise `security-fixes-from` without a release, write a new
`channel.toml` from the published one (step 3), sign it alone with
`scripts/release/tool.sh sign --key ~/.folio-release/release.key --version
<latest version> channel.toml`, and replace `channel.toml` and its `.sig` in
the latest release.

## Rehearsing

The scripts can run end to end with a throwaway key, for example in a cloud
session, without touching the real one:

```bash
key_dir=$(mktemp -d)
version=0.1.0-alpha.1   # the workspace's, in Cargo.toml
scripts/release/keygen.sh "$key_dir/test.key"
scripts/release/build-linux-windows.sh --allow-dirty "$version" "$key_dir/release"
mkdir "$key_dir/site"   # a channel that publishes nothing yet
scripts/release/channel.sh --first "$version" "$key_dir/release/channel.toml" \
    --channel-url "file://$key_dir/site"
scripts/release/sign.sh "$key_dir/test.key" "$version" "$key_dir/release" --allow-untrusted-key
# Install the Linux binary from a local channel, through curl, as
# `folio toolchain install` does, and run it.
FOLIO_REHEARSAL_DIR="$key_dir/release" FOLIO_REHEARSAL_VERSION="$version" \
FOLIO_REHEARSAL_PUBLIC_KEY=$(scripts/release/tool.sh public-key --hex "$key_dir/test.key") \
    cargo test -p folio-release --test release a_rehearsed_release_installs
rm -rf "$key_dir"
```

Without those variables, `cargo test -p folio-release` does the same with
fake binaries, which `scripts/check.sh` runs.
