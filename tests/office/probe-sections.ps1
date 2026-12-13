# Opens decks in PowerPoint through COM and records their sections (SPEC
# §11.3, §16.2, #1016): each section's name, first slide and slide count,
# as PowerPoint reads them, then saves a copy and reads it again, so a
# section PowerPoint drops or renames on save shows. By default it reads
# tests/office/pptx/sections.pptx, whose slides name the section each
# should be in; -In reads every .pptx in a directory instead, such as
# Folio's own decks written by check.py --out.
# Usage:
#   powershell -File tests/office/probe-sections.ps1 -Out <directory> [-In <directory>]
# <directory>\sections.json holds the results, with what differs from the
# fixture's expected sections under "failures"; the script exits with 1 if
# there are any.
param([Parameter(Mandatory)][string]$Out, [string]$In)
$ErrorActionPreference = "Stop"
$here = Split-Path -Parent $MyInvocation.MyCommand.Path
New-Item -ItemType Directory -Force $Out | Out-Null
$Out = (Resolve-Path $Out).Path
if ($In) {
  $files = Get-ChildItem $In -Filter *.pptx
} else {
  $files = @(Get-Item (Join-Path $here "pptx\sections.pptx"))
}

# The sections of the fixture: name, first slide, slide count. PowerPoint
# gives an empty section the first slide of the section after it, or 0.
$expected = @(
  @("", 1, 1),
  @("Forces", 2, 2),
  @("Interlude", -1, 0),
  @("Energy", 4, 3)
)

function Get-Sections($pres) {
  $props = $pres.SectionProperties
  $out = @()
  for ($i = 1; $i -le $props.Count; $i++) {
    $out += [ordered]@{
      name = $props.Name($i); first = $props.FirstSlide($i); count = $props.SlidesCount($i)
    }
  }
  ,$out
}

$pp = New-Object -ComObject PowerPoint.Application
$results = [ordered]@{ powerpoint = "$($pp.Build)"; files = [ordered]@{}; failures = @() }
foreach ($f in $files) {
  $info = [ordered]@{}
  try {
    # FileName, ReadOnly, Untitled, WithWindow
    $pres = $pp.Presentations.Open($f.FullName, -1, 0, 0)
  } catch {
    $info.open_error = "$($_.Exception.Message)"
    $results.failures += "$($f.Name): does not open: $($info.open_error)"
    $results.files[$f.BaseName] = $info
    continue
  }
  $info.slides = $pres.Slides.Count
  $info.sections = Get-Sections $pres
  $copy = Join-Path $Out "$($f.BaseName).saved.pptx"
  $pres.SaveCopyAs($copy)
  $pres.Close()
  $again = $pp.Presentations.Open($copy, -1, 0, 0)
  $info.saved = Get-Sections $again
  $again.Close()
  if (($info.sections | ConvertTo-Json -Compress) -ne ($info.saved | ConvertTo-Json -Compress)) {
    $results.failures += "$($f.Name): the sections differ after a save"
  }
  if ($f.Name -eq "sections.pptx") {
    if ($info.sections.Count -ne $expected.Count) {
      $results.failures += "$($f.Name): $($info.sections.Count) sections, not $($expected.Count)"
    } else {
      for ($i = 0; $i -lt $expected.Count; $i++) {
        $want = $expected[$i]; $got = $info.sections[$i]
        if ($got.name -ne $want[0] -or $got.count -ne $want[2] -or ($want[1] -ge 0 -and $got.first -ne $want[1])) {
          $results.failures += "$($f.Name): section $($i + 1) is $($got | ConvertTo-Json -Compress)"
        }
      }
    }
  }
  $results.files[$f.BaseName] = $info
}
$pp.Quit()
$results | ConvertTo-Json -Depth 6 | Set-Content -Encoding UTF8 (Join-Path $Out "sections.json")
$results.failures
if ($results.failures.Count -gt 0) { exit 1 }
