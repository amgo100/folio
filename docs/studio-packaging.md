# Packaging Folio Studio

Folio Studio (`studio/`, SPEC §12.4) is packaged with
[electron-builder](https://www.electron.build/) into installers for Linux,
Windows and macOS (#158). The installers are **not signed** with a
code-signing certificate: none has been bought, and none is needed while
Studio is installed only by the people who build it. Nothing is published
from a build. Releases are paused (D-75-6), and this page also says how a
release would publish Studio once they resume.

| System  | Installers                           | Built on        | Updates itself |
|---------|--------------------------------------|-----------------|----------------|
| Linux   | AppImage and `.deb` (x86-64)         | Linux           | yes            |
| Windows | NSIS installer `.exe` (x64)          | Windows         | yes            |
| macOS   | `.dmg` and `.zip` (Apple silicon, Intel) | a Mac (the Mac support milestone) | no, until signed |

## What goes in

`studio/scripts/package.mjs` (`npm run package -w @folio/studio`) does
the whole build:

1. It builds the folio-node addon with `scripts/addon/build.sh`, as a
   host's package of one commit's binaries (`docs/addon.md`; on a Mac for
   both architectures), unless `--addon <package-dir>` names one built
   already. It refuses a package without a binary for each architecture
   the system's installers are built for.
2. It builds the workspace's packages and Studio (`npm run build
   --workspaces`: `@folio/client` and `@folio/viewer`'s `dist`, the type
   check and `studio/dist`).
3. It stages the app in `studio/release/app`: `dist/`, a `package.json`
   whose version is the compiler's (`[workspace.package]` in
   `Cargo.toml`, as a release ships the compiler and Studio from one
   tag), and in `node_modules` only what the main and core processes load
   at run time: `@folio/client`, `electron-updater` with its
   dependencies, copied from the workspace's `node_modules` as
   `package-lock.json` pins them, and the addon package as `@folio/node`.
   The renderer's modules are already in `dist/renderer/lib`.
4. It runs electron-builder with `studio/electron-builder.yml` and
   `--publish never`, on the Electron version the workspace pins. For the
   running system's targets, the workspace's own unpacked Electron is
   used instead of a download, except on a Mac, whose targets are of two
   architectures.

The installers, `latest*.yml` and the unpacked app land in
`studio/release/out` (ignored by git). The addon is unpacked from the
asar archive, since a `.node` file cannot load from inside it, and each
system ships only its own binary. The packaged app turns off Electron's
switches it does not need (fuses: running as Node, `NODE_OPTIONS`, the
inspector, loading an app from outside `app.asar`). Studio has no icon of
its own yet, so the installers use Electron's.

### Linux

```bash
npm ci
node studio/scripts/package.mjs              # a clean checkout
node studio/scripts/package.mjs --allow-dirty  # a rehearsal
```

This needs the one-time setup of `CLAUDE.md` (Rust, Node.js 22) and
network access to GitHub, from which electron-builder downloads its
AppImage and `fpm` tools the first time. The AppImage is about 150 MB and
the `.deb` about 120 MB.

### Windows

`scripts\release\build-windows.ps1` builds the installer and `folio.exe`
from one commit (`docs/release.md`, "A pre-release for Windows"). To build
the installer alone, build the addon first, then name its package:

```powershell
npm ci
scripts\addon\build.ps1
node studio\scripts\package.mjs --addon target\addon-dist\folio-node-<api>-<commit>
```

electron-builder downloads NSIS the first time. The installer lets the
user choose where to install, per user without administrator rights.

### macOS

On the Mac, build the addon for both architectures, then package:

```bash
scripts/addon/build.sh aarch64-apple-darwin x86_64-apple-darwin
node studio/scripts/package.mjs --addon target/addon-dist/folio-node-<api>-<commit>
```

Until there is a Developer ID, the app is signed ad hoc (`identity: "-"`),
which Apple silicon needs to run it at all, with the hardened runtime
off, since its library validation would refuse the addon under an ad hoc
signature. Once a Developer ID is set up, turn the hardened runtime back
on and add notarisation (`mac.notarize`).

### Checked in CI

`.github/workflows/studio-installers.yml` builds the Windows installer,
with `folio.exe`, and the macOS disk images on GitHub's runners: Windows
when Studio, its packages or the packaging changes on `main`, on pull
requests that change the packaging, and by hand, then fully optimised;
macOS once a day on `main` and by hand. It installs each (on macOS the Apple silicon one) and runs
`node studio/scripts/check-package.mjs <executable>`, which opens the
acceptance exam in the installed app and waits for its pages; with
`lesson --present` on Windows, it then presents the lesson. The
installers, built with little optimisation to save the runners' time
except by hand, are thrown away with the runner: none is uploaded or published,
and a release's are built as above. The script checks any packaged Studio,
such as `studio/release/out/linux-unpacked/folio-studio`.

## What an unsigned build shows its users

- **Windows.** SmartScreen stops the installer with *Windows protected
  your PC* and *Unknown publisher*. The user chooses *More info*, then
  *Run anyway*. A browser may also warn that the download is not commonly
  downloaded, and Edge may need *Keep* from the download's menu. Some
  antivirus programs scan or quarantine unsigned installers on first
  run.
- **macOS.** Gatekeeper refuses to open an app that is not notarised:
  *"Folio Studio" can't be opened because Apple cannot check it for
  malicious software* (macOS 15 and later: *Apple could not verify…*). The
  user opens **System Settings → Privacy & Security** and chooses **Open
  Anyway** under the message about Folio Studio, then confirms. On older
  macOS, Control-click the app and choose *Open*. Running
  `xattr -dr com.apple.quarantine "/Applications/Folio Studio.app"` also
  works.
- **Linux.** Nothing asks for a signature. The AppImage must be made
  executable (`chmod +x`) and needs FUSE 2 (`libfuse2`, or `libfuse2t64`
  on Ubuntu 24.04). Where AppArmor restricts unprivileged user namespaces
  (Ubuntu 23.10 and later), Chromium's sandbox cannot start from an
  AppImage. The `.deb` installs an AppArmor profile for Studio, so prefer
  it there. Running the AppImage with `--no-sandbox` works but turns the
  renderer sandbox off.

## Updates

Installed Studio updates itself with
[electron-updater](https://www.electron.build/auto-update) from this
repository's GitHub Releases (`publish` in `electron-builder.yml`, which
electron-builder writes into the app as `resources/app-update.yml`).
Once at start (`studio/src/main/update.ts`), a packaged Studio reads the
latest release's `latest-linux.yml` (Linux) or `latest.yml` (Windows).
When that names a newer version, it downloads the installer for how
Studio was installed (the AppImage, the `.deb` through `pkexec`, which
asks for the user's password, or the NSIS installer) and checks it
against the file's SHA-512 in that `latest*.yml`. Studio then checks the
download's release signature (below). Only an update that passes is
installed, when Studio quits cleanly, with a system notification first.
A failure (offline, no release yet, *No published versions on GitHub*,
or a refused update) is only logged.

- There is no update check in a build run from the checkout
  (`npm start`, the tests), on macOS until the app is signed (Squirrel.Mac
  refuses unsigned updates), while Studio trusts no release key (as now,
  D-75-6), or with `FOLIO_STUDIO_UPDATES=off`.
- The repository is public, so the updater needs no token. Were it made
  private again, every check would fail (and only be logged) until the
  releases moved to a public repository or a bucket (`publish`).

### What an update is checked against

Without a code-signing certificate, nothing in the installer itself says
who built it, and the SHA-512 in `latest*.yml` only says that the
installer is the file that `latest*.yml` names: both come from the same
release, so whoever can replace one can replace both. Studio therefore
checks each update as `folio toolchain install` checks a compiler
(SPEC §14.3, #1541):

- Each installer is signed with the release key by `folio-release sign`
  (`docs/release.md`), which writes `<installer>.sig` beside it: an
  Ed25519 signature of `folio release signature 1`, the installer's path
  on the channel (`download/v<version>/<file name>`) and its SHA-256.
  The tool signs only installers named for the release's own version
  (`folio-studio-<version>-…`, `artifactName` in `electron-builder.yml`).
- Studio carries the release's public keys (`RELEASE_KEYS` in
  `studio/src/main/update-verify.ts`, the keys of
  `crates/folio/src/toolchain.rs`, which `studio/test/update.test.mjs`
  checks are the same). After the download, it fetches
  `<installer>.sig` from the same release and checks it against the
  downloaded bytes, the version and the file name. A missing or malformed
  signature, a signature by another key, or one of another file or
  version refuses the update.
- electron-updater's own install on quit is turned off
  (`autoInstallOnAppQuit`); Studio installs the update on quit itself,
  only after the check passes.

What this protects against, and what it does not:

| Threat | Protected |
|--------|-----------|
| An installer and its `latest*.yml` replaced on the release, by someone with write access to the repository or a stolen GitHub token | yes: they cannot sign without the release key, which is never in a repository or on GitHub |
| A download altered on the way (a proxy, a mirror, a corrupted file) | yes |
| An old release's installer offered again under a newer version | yes: the version is in the signed message |
| A stolen release key | no: rotate the key in both places and release a Studio that trusts only the new key |
| Holding updates back (an attacker serving no newer `latest*.yml`) | no: Studio keeps its version and logs nothing unusual |
| Code on the user's machine replacing the downloaded file between the check and the install | no: such code can already change the installed app |
| The first install | no: the person installing checks the `.sig` by hand (`folio-release verify`) or trusts the download page |

Until the first release there are no release keys, so Studio never
checks for updates. Signing on Windows (`win.signtoolOptions.publisherName`)
later adds electron-updater's own check that an update is signed by the
same publisher, beside this one.

### How a release feeds it

Studio is released with the compiler, from the same commit and tag, in
the same GitHub release. `folio toolchain install` reads `channel.toml`
from `releases/latest/download/`, and electron-updater reads the same
latest release, so both have to be on it. In step 5 of
`docs/release.md` ("Tag and publish"), before the release is published:

1. On the release commit, build the installers on each system as above.
   Their version is the release's, read from `Cargo.toml`.
2. Sign each installer with the release key, as the compiler's binaries
   are signed (`folio-release sign --key <key> --version <version>
   folio-studio-<version>-…`), which writes its `.sig`.
3. Upload to the release, beside the compiler's files: the AppImage, the
   `.deb`, the NSIS `.exe` and its `.blockmap`, the `.dmg` and `.zip` files
   once macOS is built, each installer's `.sig`, and `latest-linux.yml`,
   `latest.yml` and `latest-mac.yml`. The `latest*.yml` files are what
   installed Studios read. An installer without them is never offered as
   an update, and one without its `.sig` is downloaded but refused.
4. Publish the release as the latest release, as `docs/release.md`
   says. A draft or a pre-release is not offered.

A Studio fix between compiler releases needs a release of its own, which
the channel also sees, so such fixes wait for the next release while
releases are paused.
