# Opens the DOCX and PPTX files Folio writes in Word and PowerPoint through
# COM (SPEC §14.2, decision D-88-1): run at the end of an epic or milestone.
# For each file it records whether it opened without a repair, how Word or
# PowerPoint reads its styles, shapes and animation effects, and the same
# after a save and a re-open; it exports each document to PDF and each slide
# to PNG, and plays each deck's animations into a video.
#
# Usage, on Windows with Word and PowerPoint (Microsoft 365) installed:
#   python tests/office/check.py --out <packages>      # on any machine
#   powershell -File tests/office/probe-outputs.ps1 -In <packages> -Out <directory> [-SkipVideo] [-SkipRestyle]
# then send back <directory>\outputs.json, and the PDFs, PNGs and videos of
# any file it lists under "failures".
#
# A file that needs a repair fails to open: with alerts off and
# OpenAndRepair off, Word and PowerPoint raise an error instead of the
# "found unreadable content" prompt. Each DOCX also goes through the restyle
# check of probe-restyle.ps1 (every main style changed in turn restyles its
# instances and nothing else), recorded under `restyle`, unless -SkipRestyle
# is given. Exits with 1 if any file fails.
param(
  [Parameter(Mandatory)][string]$In,
  [Parameter(Mandatory)][string]$Out,
  [switch]$SkipVideo,
  [switch]$SkipRestyle
)
$ErrorActionPreference = "Stop"
. (Join-Path (Split-Path -Parent $MyInvocation.MyCommand.Path) "probe-restyle.ps1")
$In = (Resolve-Path $In).Path
New-Item -ItemType Directory -Force $Out | Out-Null
$Out = (Resolve-Path $Out).Path
$results = [ordered]@{ files = [ordered]@{}; failures = @() }

function Fail($name, $why) {
  $script:results.failures += [ordered]@{ file = $name; why = $why }
  "FAIL $name`: $why"
}

# Word: paragraph styles in use, and whether each exists in the document.
$docs = @(Get-ChildItem $In -Filter *.docx)
if ($docs.Count -gt 0) {
  $word = New-Object -ComObject Word.Application
  $word.Visible = $false
  $word.DisplayAlerts = 0
  $results.word = "$($word.Version) build $($word.Build)"
  function Open-Doc($path) {
    # FileName, ConfirmConversions, ReadOnly, AddToRecentFiles, PasswordDocument,
    # PasswordTemplate, Revert, WritePasswordDocument, WritePasswordTemplate,
    # Format, Encoding, Visible, OpenAndRepair, DocumentDirection, NoEncodingDialog
    $word.Documents.Open($path, $false, $true, $false, "", "", $false, "", "", 0, 0, $false, $false, 0, $true)
  }
  function Get-Styles($doc) {
    $used = [ordered]@{}
    foreach ($p in $doc.Paragraphs) {
      $s = $p.Style.NameLocal
      if ($used.Contains($s)) { $used[$s] += 1 } else { $used[$s] = 1 }
    }
    [ordered]@{
      pages = $doc.ComputeStatistics(2); paragraphs = $doc.Paragraphs.Count
      styles_used = $used; styles_defined = $doc.Styles.Count
      inline_pictures = $doc.InlineShapes.Count; equations = $doc.OMaths.Count
    }
  }
  foreach ($f in $docs) {
    $info = [ordered]@{}
    $before = $results.failures.Count
    try { $doc = Open-Doc $f.FullName } catch {
      $info.open_error = "$($_.Exception.Message)"
      $results.files[$f.Name] = $info
      Fail $f.Name "Word did not open it without a repair: $($info.open_error)"
      continue
    }
    # A step that fails is recorded under `error` with its name, and the
    # file's other checks still run.
    $step = "reading it"
    try {
      $info.read = Get-Styles $doc
      $base = Join-Path $Out $f.BaseName
      $step = "exporting a PDF"
      $doc.SaveAs2("$base.pdf", 17)  # wdFormatPDF
      $copy = "$base.roundtrip.docx"
      $step = "saving a copy"
      $doc.SaveAs2($copy, 16)  # wdFormatDocumentDefault
      $doc.Close(0)
      $doc = $null
      $step = "re-opening the copy"
      $doc = Open-Doc $copy
      $info.roundtrip = Get-Styles $doc
      if (($info.read | ConvertTo-Json -Depth 4) -ne ($info.roundtrip | ConvertTo-Json -Depth 4)) {
        Fail $f.Name "Word reads it differently after a save"
      }
    } catch {
      $info.error = "$step`: $($_.Exception.Message)"
      Fail $f.Name "Word failed $($info.error)"
    } finally {
      if ($null -ne $doc) { try { $doc.Close(0) } catch { } }
      $doc = $null
    }
    if (-not $SkipRestyle) {
      try { $info.restyle = Test-Restyle $word $f.FullName } catch {
        $info.restyle = [ordered]@{ error = "$($_.Exception.Message)"; failures = @() }
        Fail $f.Name "the restyle check stopped: $($info.restyle.error)"
      }
      foreach ($x in $info.restyle.failures) { Fail $f.Name "restyle: $x" }
    }
    $results.files[$f.Name] = $info
    if ($results.failures.Count -eq $before) { "ok   $($f.Name)" }
  }
  if ($word.Documents.Count -eq 0) { $word.Quit() }
}

# PowerPoint: shapes and the effects of each slide's main sequence.
$decks = @(Get-ChildItem $In -Filter *.pptx)
if ($decks.Count -gt 0) {
  $pp = New-Object -ComObject PowerPoint.Application
  $results.powerpoint = "$($pp.Build)"
  function Get-Deck($pres) {
    $slides = @()
    foreach ($slide in $pres.Slides) {
      $shapes = @()
      foreach ($s in $slide.Shapes) {
        $text = ""
        if ($s.HasTextFrame) { $text = $s.TextFrame2.TextRange.Text }
        $shapes += [ordered]@{ name = $s.Name; type = $s.Type; text = $text }
      }
      $effects = @()
      foreach ($e in $slide.TimeLine.MainSequence) {
        $effects += [ordered]@{
          shape = $e.Shape.Name; type = $e.EffectType; exit = $e.Exit
          trigger = $e.Timing.TriggerType; duration = $e.Timing.Duration
          paragraph = $e.Paragraph; display = $e.DisplayName
        }
      }
      $slides += [ordered]@{
        index = $slide.SlideIndex; layout = $slide.CustomLayout.Name
        shapes = $shapes; effects = $effects
      }
    }
    ,$slides
  }
  foreach ($f in $decks) {
    $info = [ordered]@{}
    $before = $results.failures.Count
    try {
      # FileName, ReadOnly, Untitled, WithWindow
      $pres = $pp.Presentations.Open($f.FullName, -1, 0, 0)
    } catch {
      $info.open_error = "$($_.Exception.Message)"
      $results.files[$f.Name] = $info
      Fail $f.Name "PowerPoint did not open it without a repair: $($info.open_error)"
      continue
    }
    $step = "reading it"
    try {
      $info.read = Get-Deck $pres
      $dir = Join-Path $Out $f.BaseName
      $step = "exporting the slides"
      New-Item -ItemType Directory -Force $dir | Out-Null
      foreach ($slide in $pres.Slides) {
        $slide.Export((Join-Path $dir "slide$($slide.SlideIndex).png"), "PNG", 1280, 720)
      }
      $hasEffects = @($info.read | Where-Object { $_.effects.Count -gt 0 }).Count -gt 0
      $busy = $false
      if ($hasEffects -and -not $SkipVideo) {
        $step = "playing it into a video"
        # Plays every step: FileName, UseTimingsAndNarrations, DefaultSlideDuration,
        # VertResolution, FramesPerSecond, Quality.
        $pres.CreateVideo((Join-Path $dir "$($f.BaseName).mp4"), -1, 2, 720, 30, 85)
        $deadline = (Get-Date).AddMinutes(10)
        while ($pres.CreateVideoStatus -ne 3 -and $pres.CreateVideoStatus -ne 4) {
          if ((Get-Date) -gt $deadline) { break }
          Start-Sleep -Milliseconds 500
        }
        $info.video_status = $pres.CreateVideoStatus
        if ($info.video_status -ne 3) { Fail $f.Name "PowerPoint could not play its animations into a video" }
        # Still rendering after the deadline: the deck is busy, so it is
        # neither saved nor closed (PowerPoint is then left running).
        $busy = $info.video_status -ne 3 -and $info.video_status -ne 4
      }
      if (-not $busy) {
        $copy = Join-Path $Out "$($f.BaseName).roundtrip.pptx"
        $step = "saving a copy"
        $pres.SaveCopyAs($copy)
        $pres.Close()
        $pres = $null
        $step = "re-opening the copy"
        $pres = $pp.Presentations.Open($copy, -1, 0, 0)
        $info.roundtrip = Get-Deck $pres
        if (($info.read | ConvertTo-Json -Depth 6) -ne ($info.roundtrip | ConvertTo-Json -Depth 6)) {
          Fail $f.Name "PowerPoint reads it differently after a save"
        }
      } else { $pres = $null }
    } catch {
      $info.error = "$step`: $($_.Exception.Message)"
      Fail $f.Name "PowerPoint failed $($info.error)"
    } finally {
      if ($null -ne $pres) { try { $pres.Close() } catch { } }
      $pres = $null
    }
    $results.files[$f.Name] = $info
    if ($results.failures.Count -eq $before) { "ok   $($f.Name)" }
  }
  if ($pp.Presentations.Count -eq 0) { $pp.Quit() }
}

$results | ConvertTo-Json -Depth 10 | Set-Content -Encoding utf8 (Join-Path $Out "outputs.json")
"wrote $Out"
if ($results.failures.Count -gt 0) { exit 1 }
