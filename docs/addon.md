# Prebuilt folio-node binaries

`folio-node` is Folio as a Node.js native addon, which a host application
such as Teaching Assistant loads in a utility process of its own (SPEC
§12.4, D-1376-1). Its API is in `crates/folio-node/API.md`. This page says
how its binaries are built for Windows, macOS and Linux and how a host
bundles them without building Rust (#1379).

The binaries are internal build artifacts for the maintainer's own
applications, not releases (D-75-6): they are kept privately, beside the
host that bundles them or in a private store, never published; each is
recorded with the commit it was built from; none is signed by Folio. The
macOS ones are built on the maintainer's Mac, as release binaries are
(D-75-4, D-75-5, SPEC §14.3), and signed by the host application that
bundles them (SPEC §15, E1).

## The package

The scripts in `scripts/addon/` build into one npm package directory,
`target/addon-dist/folio-node-<api>-<commit>/`, which holds the binaries
of one commit for every system built so far:

| File | What it is |
| --- | --- |
| `package.json` | `@folio/node`, version the host API version (`version().api`), private; `folio.commit`, `folio.compiler` and `folio.api` record what it was built from |
| `index.js` | The loader: picks the binary for the process's platform and architecture, and fails, naming the systems the package holds, on another (`scripts/addon/index.js`) |
| `folio-node.<system>.node` | The addon for one system, named as napi-rs names them: `linux-x64-gnu`, `linux-arm64-gnu`, `win32-x64-msvc`, `darwin-arm64`, `darwin-x64` |
| `build/<system>.json` | The record of that binary: its target, SHA-256, commit, whether the checkout had uncommitted changes, compiler and API versions, `rustc`, the glibc it needs (Linux) and the system that built it |
| `dictionaries/` | Spell checking's Hunspell dictionaries (British and American English, Polish), with their licences: the addon carries none, and a host loads those it wants with `loadDictionary(name, aff, dic)` (D-1587-1; Folio Studio loads all of them) |
| `LICENSE`, `NOTICE`, `THIRD-PARTY-LICENCES-<target>.txt` | Folio's licence and notices, and the licences of the crates each binary links, as a release carries them |

The addon is a Node-API module (Node-API 4 and later), so one binary
loads in every Node.js and Electron version on its system: nothing is
rebuilt for a host's Electron. The Linux binary links the build machine's
glibc and needs that version or newer; its record names it.

## Building

Each binary is built natively on its own system, from a clean checkout of
the commit, with the locked dependencies, the paths into the checkout and
into Cargo's home remapped as the release scripts remap them, and without
the release profile's line tables, which would make it about five times
its size in every installer (symbols stay, so a backtrace names its
functions). Where `node`
is on the path, the script then loads the package as a host does, opens
the acceptance lesson from memory, compiles every build, steps through its
deck (`crates/folio-node/tests/smoke.mjs`) and checks it offers the
recorded API (`tests/compat.mjs --exact`). `--allow-dirty` (`-AllowDirty`)
rehearses from a checkout with uncommitted changes, and the record says
so; `--pack` (`-Pack`) also writes the package as an npm tarball,
`folio-node-<api>-<commit>.tgz`, beside its directory.

**Linux** (x64; a cloud session will do):

```sh
scripts/addon/build.sh --pack
```

It builds the host's own target, `x86_64-unknown-linux-gnu`, or the
targets it is given (`aarch64-unknown-linux-gnu` on an ARM machine).

**Windows** (x64), in PowerShell on a Windows machine with Rust's MSVC
toolchain (`rustup target add x86_64-pc-windows-msvc`), the Visual Studio
C++ build tools, Git and Node.js:

```powershell
git checkout <the commit the Linux binary was built from>
scripts\addon\build.ps1 -Into <the package directory from Linux> -Pack
```

*Without Visual Studio* (on a machine where you are not an administrator,
which the Build Tools installer needs), `xwin` downloads Microsoft's C
runtime and Windows SDK libraries into your home folder, accepting
Microsoft's licence for them, and Rust's own `rust-lld` links against
them; the C and assembly that `psm` and `stacker` compile need `clang-cl`
and `llvm-lib`, as LLVM ships them (llvm-mingw's `bin` has `llvm-lib`; make
`clang-cl.exe` a hard link to its versioned `clang-NN.exe`, not to its
`clang.exe` wrapper, which reads its own name as a target triple). In
PowerShell, with the MSVC toolchain installed
(`rustup toolchain install stable-x86_64-pc-windows-msvc`):

```powershell
cargo install xwin --locked
xwin --accept-license --arch x86_64 splat --disable-symlinks --output $HOME\.xwin
$x = "$HOME\.xwin"; $llvm = "<the directory of clang-cl.exe and llvm-lib.exe>"
$env:RUSTUP_TOOLCHAIN = "stable-x86_64-pc-windows-msvc"
$env:CARGO_TARGET_X86_64_PC_WINDOWS_MSVC_LINKER = "rust-lld"
$env:LIB = "$x\crt\lib\x86_64;$x\sdk\lib\um\x86_64;$x\sdk\lib\ucrt\x86_64"
$env:INCLUDE = "$x\crt\include;$x\sdk\include\ucrt;$x\sdk\include\um;$x\sdk\include\shared"
$env:CC_x86_64_pc_windows_msvc = "$llvm\clang-cl.exe"
$env:AR_x86_64_pc_windows_msvc = "$llvm\llvm-lib.exe"
scripts\addon\build.ps1 -Pack
```

`splat` ends with an error about a symlink it cannot make without
administrator rights (`os error 1314`); the libraries and headers the build
needs are already written by then.

Either way, the addon links the C runtime dynamically: it loads
`VCRUNTIME140.dll` from the system (the Visual C++ Redistributable, which
most Windows machines have; Node.js's own folder holds no copy). A host
that cannot count on it ships the redistributable with its installer.

Without `-Into`, it starts a package of its own. A package holds one
commit's binaries, so both scripts refuse to add a binary built from
another commit.

**macOS** (Apple silicon and Intel), on the maintainer's Mac, after
`rustup target add aarch64-apple-darwin x86_64-apple-darwin`:

```sh
scripts/addon/build.sh --into <the package directory> --pack \
    aarch64-apple-darwin x86_64-apple-darwin
```

The script loads only the binary of the Mac's own architecture. Until the
Mac is available, packages hold Linux and Windows only, and a host on
macOS gets the loader's error.

To gather one package from several machines, copy the directory from one
to the next and pass it to `--into` (`-Into`), or copy each machine's
`folio-node.<system>.node`, `build/<system>.json` and
`THIRD-PARTY-LICENCES-<target>.txt` into one directory.

## Installing in a host

A host depends on the package as a file, never on the registry:

```sh
pnpm add file:vendor/folio-node-0.2.0-0123456789ab.tgz   # or npm install
```

and loads it in its utility process with `require("@folio/node")` (or
`createRequire` from an ES module). The host keeps the tarball, or the
directory, with its source; `package.json`'s `folio.commit` and the records
in `build/` say which Folio it carries. To check a new package before
taking it, the host runs `compat.mjs` against the API surface it records
(`crates/folio-node/API.md`):

```sh
node path/to/folio/crates/folio-node/tests/compat.mjs ./node_modules/@folio/node host-surface.json
```

### electron-builder

electron-builder rebuilds only packages that build native code on install
(a `binding.gyp` or an install script), and this package has neither, so
it takes the binaries as they are. Two settings in the host's
`electron-builder` configuration matter:

```yaml
# A .node file cannot load from inside the asar archive.
asarUnpack:
  - "node_modules/@folio/node/**"
# Ship each system only its own binary.
linux:
  files: ["!node_modules/@folio/node/folio-node.{win32,darwin}-*.node"]
win:
  files: ["!node_modules/@folio/node/folio-node.{linux,darwin}-*.node"]
mac:
  files: ["!node_modules/@folio/node/folio-node.{linux,win32}-*.node"]
```

`npmRebuild: false` is not needed for this package, though a host with no
other native modules may set it to skip the rebuild step.

On macOS, electron-builder signs every Mach-O file in the app, the addon
in `app.asar.unpacked` included, with the host's identity, so the hardened
runtime loads it under library validation; no entitlement that turns
library validation off is needed. Until Studio has a Developer ID, it is
signed ad hoc with the hardened runtime off instead
(`docs/studio-packaging.md`). Windows and Linux load the addon
unsigned.

Folio Studio's own configuration, `studio/electron-builder.yml`, is a
worked example, and `studio/scripts/package.mjs` stages a package built
here into its app.
