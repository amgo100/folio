# Builds folio-node, the addon that host applications load (SPEC §12.4),
# for Windows x64 (x86_64-pc-windows-msvc) into an npm package directory,
# as scripts/addon/build.sh does on Linux and macOS (docs/addon.md). The
# binary is an internal build artifact, not a release (D-75-6): unsigned,
# kept privately, recorded with the commit it was built from.
#
# Needs Rust (rustup, the MSVC toolchain and the Visual Studio C++ build
# tools), Git and, to load the package before the script ends, Node.js.
#
# Usage, from any directory, in PowerShell 5.1 or 7:
#   scripts\addon\build.ps1 [-AllowDirty] [-Into <package-dir>] [-Pack]
#   -AllowDirty  build from a checkout with uncommitted changes (a rehearsal;
#                the record says so)
#   -Into        add the binary to a package another system built from the
#                same commit (by default target\addon-dist\folio-node-<api>-<commit>)
#   -Pack        also write the package as an npm tarball beside its directory,
#                folio-node-<api>-<commit>.tgz
param(
    [switch]$AllowDirty,
    [string]$Into = "",
    [switch]$Pack
)
$ErrorActionPreference = "Stop"
Set-StrictMode -Version 3

function Invoke-Checked {
    param([string]$Exe, [string[]]$Arguments)
    & $Exe @Arguments
    if ($LASTEXITCODE -ne 0) { throw "$Exe $($Arguments -join ' ') failed ($LASTEXITCODE)" }
}

$root = (Resolve-Path (Join-Path $PSScriptRoot "..\..")).Path
$target = "x86_64-pc-windows-msvc"
$platform = "win32-x64-msvc"
$nodeFile = "folio-node.$platform.node"

# PowerShell 5.1 runs only on Windows and has no $IsWindows.
if ($PSVersionTable.PSEdition -eq "Core" -and -not $IsWindows) {
    throw "build the Windows binary on Windows; build.sh builds Linux and macOS"
}
$installed = & rustup target list --installed
if ($installed -notcontains $target) {
    throw "the Rust target $target is not installed: rustup target add $target"
}

$dirty = $false
if (& git -C $root status --porcelain) {
    if (-not $AllowDirty) {
        throw "the checkout has uncommitted changes; build from a clean one (or rehearse with -AllowDirty)"
    }
    $dirty = $true
}
$commit = (& git -C $root rev-parse HEAD).Trim()
$short = (& git -C $root rev-parse --short=12 HEAD).Trim()
$cargoToml = Get-Content (Join-Path $root "Cargo.toml") -Raw
if ($cargoToml -notmatch '(?ms)^\[workspace\.package\].*?^version = "([^"]+)"') {
    throw "cannot read the compiler version from Cargo.toml"
}
$compiler = $Matches[1]
$versionRs = Get-Content (Join-Path $root "crates\folio-node\src\version.rs") -Raw
if ($versionRs -notmatch 'pub const API_VERSION: &str = "([^"]+)";') {
    throw "cannot read the API version from crates\folio-node\src\version.rs"
}
$api = $Matches[1]

$pkg = if ($Into) { $Into } else { Join-Path $root "target\addon-dist\folio-node-$api-$short" }
# Absolute, as .NET, npm and Node's require read the path from other
# directories than PowerShell's location.
$pkg = [IO.Path]::GetFullPath([IO.Path]::Combine((Get-Location).ProviderPath, $pkg))
$manifest = Join-Path $pkg "package.json"
if (Test-Path $manifest) {
    # One package holds the binaries of one commit, so that a host loads
    # the same compiler and API on every system.
    $theirs = (Get-Content $manifest -Raw | ConvertFrom-Json).folio.commit
    if ($theirs -ne $commit) { throw "$pkg was built from $theirs, not $commit" }
} else {
    New-Item -ItemType Directory -Force (Join-Path $pkg "build") | Out-Null
    $package = [ordered]@{
        name = "@folio/node"
        version = $api
        private = $true
        description = "Folio as a Node.js native addon for host applications (prebuilt; docs/addon.md)."
        license = "Apache-2.0"
        main = "index.js"
        files = @("index.js", "*.node", "build/", "dictionaries/", "LICENSE", "NOTICE", "THIRD-PARTY-LICENCES-*.txt")
        folio = [ordered]@{ commit = $commit; compiler = $compiler; api = $api }
    }
    # UTF-8 without a byte order mark, which npm reads.
    [IO.File]::WriteAllText($manifest, ($package | ConvertTo-Json -Depth 4) + "`n")
    foreach ($f in @("scripts\addon\index.js", "LICENSE", "NOTICE")) {
        Copy-Item (Join-Path $root $f) $pkg
    }
    # Spell checking's dictionaries, which the host loads (D-1587-1).
    Copy-Item (Join-Path $root "dictionaries") $pkg -Recurse
}

# The C runtime is linked in: neither Electron nor every Windows PC has
# Microsoft's redistributable one, without which the addon would not load.
# The paths into the checkout and into Cargo's home, remapped as build.sh
# remaps them, so the binary does not carry the builder's directories. The
# C code that build scripts compile with MSVC keeps its paths: cl.exe has
# no documented prefix map.
$cargoHome = if ($env:CARGO_HOME) { $env:CARGO_HOME } else { Join-Path $HOME ".cargo" }
$env:CARGO_ENCODED_RUSTFLAGS = "--remap-path-prefix=$root=/folio" + [char]0x1f +
    "--remap-path-prefix=$cargoHome=/cargo" + [char]0x1f + "-Ctarget-feature=+crt-static"
# Without the release profile's line tables, as build.sh builds; symbols
# stay, so a backtrace still names its functions.
$env:CARGO_PROFILE_RELEASE_DEBUG = "false"
$env:CARGO_PROFILE_RELEASE_STRIP = "debuginfo"
# The commit that `version()` and Studio name; none for a dirty checkout,
# which no commit describes.
if ($dirty) { Remove-Item Env:FOLIO_COMMIT -ErrorAction SilentlyContinue } else { $env:FOLIO_COMMIT = $commit }
$buildDir = Join-Path $root "target\addon-dist\build"
Write-Host "==> folio-node (API $api, compiler $compiler) for $target"
try {
    Invoke-Checked cargo @("build", "--release", "--locked",
        "--manifest-path", (Join-Path $root "Cargo.toml"), "--target-dir", $buildDir,
        "--target", $target, "-p", "folio-node", "--lib")
} finally {
    Remove-Item Env:CARGO_ENCODED_RUSTFLAGS, Env:CARGO_PROFILE_RELEASE_DEBUG, Env:CARGO_PROFILE_RELEASE_STRIP
    Remove-Item Env:FOLIO_COMMIT -ErrorAction SilentlyContinue
}
Copy-Item (Join-Path $buildDir "$target\release\folio_node.dll") (Join-Path $pkg $nodeFile)
Invoke-Checked cargo @("run", "--quiet", "--locked", "--release",
    "--manifest-path", (Join-Path $root "Cargo.toml"), "-p", "folio-release", "--",
    "licences", "--package", "folio-node", "--target", $target,
    "--out", (Join-Path $pkg "THIRD-PARTY-LICENCES-$target.txt"))

$sha = (Get-FileHash -Algorithm SHA256 (Join-Path $pkg $nodeFile)).Hash.ToLowerInvariant()
$record = [ordered]@{
    target = $target
    file = $nodeFile
    sha256 = $sha
    commit = $commit
    dirty = $dirty
    compiler = $compiler
    api = $api
    rustc = (& rustc -V).Trim()
    glibc = $null
    system = "Windows $([Environment]::OSVersion.Version) $env:PROCESSOR_ARCHITECTURE"
}
[IO.File]::WriteAllText((Join-Path $pkg "build\$platform.json"), ($record | ConvertTo-Json) + "`n")

# The binary loaded the way a host loads it.
if (Get-Command node -ErrorAction SilentlyContinue) {
    Write-Host "==> loading the package in node $(& node --version)"
    Invoke-Checked node @((Join-Path $root "crates\folio-node\tests\smoke.mjs"), $pkg,
        (Join-Path $root "tests\corpus\lesson"))
    Invoke-Checked node @((Join-Path $root "crates\folio-node\tests\compat.mjs"), $pkg,
        (Join-Path $root "crates\folio-node\tests\api-surface.json"), "--exact")
} else {
    Write-Warning "node is not on the path: the package was not loaded"
}

if ($Pack) {
    $parent = Split-Path $pkg -Parent
    Push-Location $pkg
    try { $tarball = (& npm pack --silent --pack-destination $parent).Trim() }
    finally { Pop-Location }
    if ($LASTEXITCODE -ne 0) { throw "npm pack failed" }
    Move-Item -Force (Join-Path $parent $tarball) (Join-Path $parent "folio-node-$api-$short.tgz")
    Write-Host "packed $(Join-Path $parent "folio-node-$api-$short.tgz")"
}

Write-Host ""
$note = if ($dirty) { " with uncommitted changes" } else { "" }
Write-Host "built folio-node $api (compiler $compiler) from $commit$note into $pkg"
Write-Host "  $nodeFile  $sha"
