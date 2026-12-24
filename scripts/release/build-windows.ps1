# Builds what a Windows user installs, from one commit: `folio.exe`, zipped
# with its licences, and Folio Studio's installer (#2029). Both are unsigned
# and stay on this machine: the script publishes nothing (D-75-6), and
# docs/release.md ("A pre-release for Windows") says what to do with them.
#
# Needs Windows x64, Git, Node.js 22 with npm, and Rust (rustup, the MSVC
# toolchain and the Visual Studio C++ build tools). The first build takes
# half an hour or more. Set CARGO_PROFILE_RELEASE_OPT_LEVEL=1 to rehearse
# with little optimisation, as CI does.
#
# Usage, from any directory, in PowerShell 5.1 or 7:
#   scripts\release\build-windows.ps1 [-AllowDirty] [-Out <dir>]
#   -AllowDirty  build from a checkout with uncommitted changes (a rehearsal;
#                the version then names no commit)
#   -Out         where the files go (by default
#                target\windows-dist\<version>-<commit>); it must be new or empty
param(
    [switch]$AllowDirty,
    [string]$Out = ""
)
$ErrorActionPreference = "Stop"
Set-StrictMode -Version 3

function Invoke-Checked {
    param([string]$Exe, [string[]]$Arguments)
    & $Exe @Arguments
    if ($LASTEXITCODE -ne 0) { throw "$Exe $($Arguments -join ' ') failed ($LASTEXITCODE)" }
}

# A binary that needs Microsoft's redistributable C runtime runs on the
# machine that built it and not on a PC without it.
function Assert-SelfContained {
    param([string]$Path)
    $text = [Text.Encoding]::GetEncoding(28591).GetString([IO.File]::ReadAllBytes($Path))
    if ($text.Contains("VCRUNTIME140")) { throw "$Path needs VCRUNTIME140.dll, which not every PC has" }
}

if ($PSVersionTable.PSEdition -eq "Core" -and -not $IsWindows) { throw "run this on Windows" }
$root = (Resolve-Path (Join-Path $PSScriptRoot "..\..")).Path
$target = "x86_64-pc-windows-msvc"

$dirty = [bool](& git -C $root status --porcelain)
if ($dirty -and -not $AllowDirty) {
    throw "the checkout has uncommitted changes; build from a clean one (or rehearse with -AllowDirty)"
}
$commit = (& git -C $root rev-parse HEAD).Trim()
$short = $commit.Substring(0, 12)
$cargoToml = Get-Content (Join-Path $root "Cargo.toml") -Raw
if ($cargoToml -notmatch '(?ms)^\[workspace\.package\].*?^version = "([^"]+)"') {
    throw "cannot read the version from Cargo.toml"
}
$version = $Matches[1]

if (-not $Out) { $Out = Join-Path $root "target\windows-dist\$version-$short" }
$Out = [IO.Path]::GetFullPath([IO.Path]::Combine((Get-Location).ProviderPath, $Out))
if ((Test-Path $Out) -and (Get-ChildItem $Out -Force)) { throw "$Out is not empty; name another directory" }
New-Item -ItemType Directory -Force $Out | Out-Null
$work = Join-Path ([IO.Path]::GetTempPath()) "folio-build-$PID"
New-Item -ItemType Directory $work | Out-Null

Push-Location $root
try {
    Write-Host "==> Folio $version from $commit$(if ($dirty) { ' with uncommitted changes' })"
    # npm.cmd, as PowerShell's default policy runs no npm.ps1.
    Invoke-Checked npm.cmd @("ci", "--ignore-scripts", "--no-audit", "--no-fund")
    Invoke-Checked node @("node_modules\electron\install.js")

    # The addon first: its build shares its dependencies with folio.exe's.
    $addon = Join-Path $work "folio-node"
    & (Join-Path $root "scripts\addon\build.ps1") -AllowDirty:$AllowDirty -Into $addon
    Assert-SelfContained (Join-Path $addon "folio-node.win32-x64-msvc.node")

    Write-Host "==> folio.exe"
    # The flags of scripts\addon\build.ps1, which says why.
    $cargoHome = if ($env:CARGO_HOME) { $env:CARGO_HOME } else { Join-Path $HOME ".cargo" }
    $env:CARGO_ENCODED_RUSTFLAGS = "--remap-path-prefix=$root=/folio" + [char]0x1f +
        "--remap-path-prefix=$cargoHome=/cargo" + [char]0x1f + "-Ctarget-feature=+crt-static"
    $env:CARGO_PROFILE_RELEASE_DEBUG = "false"
    $env:CARGO_PROFILE_RELEASE_STRIP = "debuginfo"
    if ($dirty) { Remove-Item Env:FOLIO_COMMIT -ErrorAction SilentlyContinue } else { $env:FOLIO_COMMIT = $commit }
    $buildDir = Join-Path $root "target\addon-dist\build"
    try {
        Invoke-Checked cargo @("build", "--release", "--locked", "--target-dir", $buildDir,
            "--target", $target, "-p", "folio-cli", "--bin", "folio")
    } finally {
        Remove-Item Env:CARGO_ENCODED_RUSTFLAGS, Env:CARGO_PROFILE_RELEASE_DEBUG, Env:CARGO_PROFILE_RELEASE_STRIP
        Remove-Item Env:FOLIO_COMMIT -ErrorAction SilentlyContinue
    }
    $files = Join-Path $work "folio"
    New-Item -ItemType Directory $files | Out-Null
    $exe = Join-Path $files "folio.exe"
    Copy-Item (Join-Path $buildDir "$target\release\folio.exe") $exe
    Copy-Item LICENSE, NOTICE $files
    Invoke-Checked cargo @("run", "--quiet", "--locked", "--release", "-p", "folio-release", "--",
        "licences", "--target", $target, "--out", (Join-Path $files "THIRD-PARTY-LICENCES.txt"))
    Assert-SelfContained $exe

    # It names its version and commit, and builds a new exam.
    $said = (& $exe --version | Out-String).Trim()
    $expected = if ($dirty) { "folio $version" } else { "folio $version ($short)" }
    if ($said -ne $expected) { throw "folio --version says '$said', not '$expected'" }
    Push-Location $work
    try {
        Invoke-Checked $exe @("new", "exam", "trial")
        Invoke-Checked $exe @("build", "--root", "trial")
    } finally { Pop-Location }
    if (-not (Test-Path (Join-Path $work "trial\out\main-markscheme.pdf"))) { throw "the new exam wrote no mark scheme" }
    # And presents a deck live, in Microsoft Edge.
    Invoke-Checked node @("scripts\release\check-present.mjs", $exe)
    Compress-Archive (Join-Path $files "*") (Join-Path $Out "folio-$version-win-x64.zip")

    Write-Host "==> Folio Studio"
    $name = "folio-studio-$version-win-x64.exe"
    $installer = Join-Path $root "studio\release\out\$name"
    if (Test-Path $installer) { Remove-Item $installer }
    Invoke-Checked node @("studio\scripts\package.mjs", "--addon", $addon)
    Copy-Item $installer $Out

    $sums = Get-ChildItem $Out -File | Sort-Object Name | ForEach-Object {
        "$((Get-FileHash -Algorithm SHA256 $_.FullName).Hash.ToLowerInvariant())  $($_.Name)"
    }
    [IO.File]::WriteAllText((Join-Path $Out "SHA256SUMS"), ($sums -join "`n") + "`n")
} finally {
    Pop-Location
    Remove-Item -Recurse -Force $work -ErrorAction SilentlyContinue
}

Write-Host ""
Write-Host "built Folio $version from $commit$(if ($dirty) { ' with uncommitted changes' }) into $Out"
$sums | ForEach-Object { Write-Host "  $_" }
