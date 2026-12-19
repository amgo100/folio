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
   used instead of a download.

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

Build the addon on Windows first, then name its package:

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
asks for the user's password, or the NSIS installer). It checks the
download against the file's SHA-512, shows a system notification, and
installs the update when Studio quits. A failure (offline, or no release
yet, *No published versions on GitHub*) is only logged.

- There is no update check in a build run from the checkout
  (`npm start`, the tests), on macOS until the app is signed (Squirrel.Mac
  refuses unsigned updates), or with `FOLIO_STUDIO_UPDATES=off`.
- Unsigned updates are trusted as far as the release is: the files come
  over HTTPS from the repository's latest release, checked against the
  hashes in `latest*.yml` from the same release. Signing on Windows
  (`win.signtoolOptions.publisherName`) later makes electron-updater also
  check that an update is signed by the same publisher.
- The repository is public, so the updater needs no token. Were it made
  private again, every check would fail (and only be logged) until the
  releases moved to a public repository or a bucket (`publish`).

### How a release feeds it

Studio is released with the compiler, from the same commit and tag, in
the same GitHub release. `folio toolchain install` reads `channel.toml`
from `releases/latest/download/`, and electron-updater reads the same
latest release, so both have to be on it. In step 5 of
`docs/release.md` ("Tag and publish"), before the release is published:

1. On the release commit, build the installers on each system as above.
   Their version is the release's, read from `Cargo.toml`.
2. Upload to the release, beside the compiler's files: the AppImage, the
   `.deb`, the NSIS `.exe` and its `.blockmap`, the `.dmg` and `.zip` files
   once macOS is built, and `latest-linux.yml`, `latest.yml` and
   `latest-mac.yml`. The `latest*.yml` files are what installed Studios
   read. An installer without them is never offered as an update.
3. Publish the release as the latest release, as `docs/release.md`
   says. A draft or a pre-release is not offered.

A Studio fix between compiler releases needs a release of its own, which
the channel also sees, so such fixes wait for the next release while
releases are paused.
