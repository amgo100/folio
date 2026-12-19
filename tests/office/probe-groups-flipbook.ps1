# Opens the fixtures of effects on DrawingML groups (#1402) and of
# flipbooks (#1325) in PowerPoint through COM: pptx/group-effects.pptx,
# pptx/group-children.pptx and pptx/flipbook.pptx. For each deck it records
# every shape (a group with its children), every main-sequence effect with
# the shape it targets and that shape's group, and each slide's automatic
# advance; exports the slides as PNG; saves a copy and reads it again; and
# plays the deck into a video (on-click effects play one after another,
# as the video export plays them).
#
# For flipbook.pptx it then reads the video frame by frame (every
# 1000 / -Fps ms, through the Windows media composition API) into
# flipbook-frames.csv: for each frame, the colour of the square that says
# which encoding is shown, the colour of the bar that says which frame
# count, and where the red ball is along the strip. And unless -SkipShow,
# it plays flipbook.pptx as a slide show with its own timings, full
# screen for about 80 s (do not touch the machine meanwhile), and records
# when each slide comes in, by the slide show's position, into
# groups-flipbook.json (show). analyse.py reads both.
#
# Usage:
#   powershell -File tests/office/probe-groups-flipbook.ps1 -Out <directory> [-Fps 30] [-SkipVideo] [-SkipShow]
# <directory>\groups-flipbook.json holds the results, with what failed (a
# deck that does not open, a step that throws, effects or advances that
# differ after a save) under "failures"; the script exits with 1 if there
# are any.
# PowerPoint must not be running when it starts.
param(
  [Parameter(Mandatory)][string]$Out,
  [int]$Fps = 30,
  [switch]$SkipVideo,
  [switch]$SkipShow
)
$ErrorActionPreference = "Stop"
$here = Split-Path -Parent $MyInvocation.MyCommand.Path
New-Item -ItemType Directory -Force $Out | Out-Null
$Out = [string](Resolve-Path $Out).Path
if (@(Get-Process POWERPNT -ErrorAction SilentlyContinue).Count -gt 0) {
  throw "PowerPoint is running: close it first, as the probe would share it"
}
$decks = @("group-effects", "group-children", "flipbook")

function Get-Shapes($shapes) {
  $out = @()
  foreach ($s in $shapes) {
    $item = [ordered]@{ name = $s.Name; id = $s.Id; type = $s.Type; visible = $s.Visible }
    # msoGroup = 6
    if ($s.Type -eq 6) { $item.children = Get-Shapes $s.GroupItems }
    $out += $item
  }
  ,$out
}

function Get-Deck($pres) {
  $slides = @()
  foreach ($slide in $pres.Slides) {
    $effects = @()
    foreach ($e in $slide.TimeLine.MainSequence) {
      $group = $null
      try { if ($e.Shape.Child -eq -1) { $group = $e.Shape.ParentGroup.Name } } catch {}
      $effects += [ordered]@{
        shape = $e.Shape.Name; id = $e.Shape.Id; group = $group; type = $e.EffectType
        exit = $e.Exit; trigger = $e.Timing.TriggerType; duration = $e.Timing.Duration
        delay = $e.Timing.TriggerDelayTime; display = $e.DisplayName
      }
    }
    $t = $slide.SlideShowTransition
    $slides += [ordered]@{
      index = $slide.SlideIndex; shapes = Get-Shapes $slide.Shapes; effects = $effects
      advance_on_time = $t.AdvanceOnTime; advance_time = $t.AdvanceTime
    }
  }
  ,$slides
}

# What a save may change and should not: each slide's effects and advance.
function Get-Key($slides) {
  ($slides | ForEach-Object {
    $s = $_
    (@($s.effects | ForEach-Object { "$($_.shape)|$($_.group)|$($_.type)|$($_.exit)|$($_.trigger)|$($_.duration)|$($_.delay)" }) -join ";") +
      " / $($s.advance_on_time) $($s.advance_time)"
  }) -join "`n"
}

function Wait-Video($pres) {
  # The status can read 0 just after the call; wait for done (3) or failed (4).
  $deadline = (Get-Date).AddMinutes(15)
  while ($pres.CreateVideoStatus -ne 3 -and $pres.CreateVideoStatus -ne 4) {
    if ((Get-Date) -gt $deadline) { throw "video export timed out" }
    Start-Sleep -Milliseconds 500
  }
  $pres.CreateVideoStatus
}

$pp = New-Object -ComObject PowerPoint.Application
"PowerPoint $($pp.Build)"
$results = [ordered]@{ powerpoint = "$($pp.Build)"; fps = $Fps; files = [ordered]@{}; failures = @() }
foreach ($name in $decks) {
  $path = [string](Join-Path $here "pptx\$name.pptx")
  $info = [ordered]@{}
  $results.files[$name] = $info
  $step = "opening it"
  try {
    # FileName, ReadOnly, Untitled, WithWindow
    $pres = $pp.Presentations.Open($path, -1, 0, 0)
    $step = "reading it"
    $info.slides = Get-Deck $pres
    $step = "exporting its slides"
    $dir = [string](Join-Path $Out $name)
    New-Item -ItemType Directory -Force $dir | Out-Null
    foreach ($slide in $pres.Slides) {
      $slide.Export([string](Join-Path $dir "slide$($slide.SlideIndex).png"), "PNG", 1280, 720)
    }
    $step = "saving a copy"
    $copy = [string](Join-Path $Out "$name.roundtrip.pptx")
    $pres.SaveCopyAs($copy)
    if (-not $SkipVideo) {
      $step = "playing it into a video"
      $sw = [Diagnostics.Stopwatch]::StartNew()
      # FileName, UseTimingsAndNarrations, DefaultSlideDuration, VertResolution, FramesPerSecond, Quality
      $pres.CreateVideo([string](Join-Path $Out "$name.mp4"), -1, 3, 720, $Fps, 85)
      $info.video_status = Wait-Video $pres
      $info.video_seconds = [math]::Round($sw.Elapsed.TotalSeconds, 1)
      if ($info.video_status -ne 3) { throw "the video export failed" }
    }
    $pres.Close()
    $step = "reading the saved copy"
    $pres = $pp.Presentations.Open($copy, -1, 0, 0)
    $info.roundtrip_slides = Get-Deck $pres
    $pres.Close()
    if ((Get-Key $info.slides) -ne (Get-Key $info.roundtrip_slides)) {
      $results.failures += "${name}: the effects or advances differ after a save"
    }
  } catch {
    $info.error = "$step`: $($_.Exception.Message)"
    $results.failures += "${name}: $($info.error)"
    try { $pres.Close() } catch {}
  }
  $results | ConvertTo-Json -Depth 10 | Set-Content -Encoding UTF8 (Join-Path $Out "groups-flipbook.json")
}

# The flipbook deck as a slide show with its own timings: when each slide
# comes in, by a stopwatch, polling the show's position.
if (-not $SkipShow) {
  $show = [ordered]@{}
  $results.show = $show
  try {
    $pres = $pp.Presentations.Open([string](Join-Path $here "pptx\flipbook.pptx"), -1, 0, -1)
    $count = $pres.Slides.Count
    $settings = $pres.SlideShowSettings
    $settings.AdvanceMode = 2  # ppSlideShowUseSlideTimings
    $settings.ShowType = 1     # ppShowTypeSpeaker, full screen
    $win = $settings.Run()
    $sw = [Diagnostics.Stopwatch]::StartNew()
    $last = -1; $since = 0; $log = @()
    while ($sw.Elapsed.TotalMinutes -lt 4) {
      try { $pos = $win.View.CurrentShowPosition; $state = $win.View.State } catch { break }
      if ($state -eq 5) { break }  # ppSlideShowDone
      $ms = $sw.ElapsedMilliseconds
      if ($pos -ne $last) { $log += ,@($ms, $pos); $last = $pos; $since = $ms }
      elseif ($pos -eq $count -and $ms - $since -gt 4000) { break }
      Start-Sleep -Milliseconds 1
    }
    try { $win.View.Exit() } catch {}
    $show.slides = $count
    $show.log = $log
    $pres.Close()
  } catch {
    $show.error = "$($_.Exception.Message)"
    $results.failures += "flipbook: the slide show: $($show.error)"
  }
}
$results | ConvertTo-Json -Depth 10 | Set-Content -Encoding UTF8 (Join-Path $Out "groups-flipbook.json")
if ($pp.Presentations.Count -eq 0) { $pp.Quit() }

# The flipbook's video, frame by frame: the encoding square's colour at its
# centre, the frame bar's colour, and the red ball's extent along the
# strip's middle row, in slide points (frames read at 960 x 540, a pixel to
# the point). The places are generate.py's FLIP_* constants.
$video = [string](Join-Path $Out "flipbook.mp4")
if (-not $SkipVideo -and (Test-Path $video)) {
  Add-Type -AssemblyName System.Runtime.WindowsRuntime
  Add-Type -AssemblyName System.Drawing
  $asTask = ([System.WindowsRuntimeSystemExtensions].GetMethods() | Where-Object {
      $_.Name -eq "AsTask" -and $_.GetParameters().Count -eq 1 -and
      $_.GetParameters()[0].ParameterType.Name -eq 'IAsyncOperation`1' })[0]
  function Wait-Op($op, [type]$type) {
    $t = $asTask.MakeGenericMethod($type).Invoke($null, @($op)); [void]$t.Wait(-1); $t.Result
  }
  [void][Windows.Storage.StorageFile, Windows.Storage, ContentType = WindowsRuntime]
  [void][Windows.Media.Editing.MediaComposition, Windows.Media.Editing, ContentType = WindowsRuntime]
  [void][Windows.Graphics.Imaging.ImageStream, Windows.Graphics, ContentType = WindowsRuntime]
  $file = Wait-Op ([Windows.Storage.StorageFile]::GetFileFromPathAsync($video)) ([Windows.Storage.StorageFile])
  $clip = Wait-Op ([Windows.Media.Editing.MediaClip]::CreateFromFileAsync($file)) ([Windows.Media.Editing.MediaClip])
  $comp = New-Object Windows.Media.Editing.MediaComposition
  # PowerShell 5.1 cannot call IVector methods on a WinRT object directly.
  [void][System.Collections.Generic.ICollection[Windows.Media.Editing.MediaClip]].GetMethod("Add").Invoke($comp.Clips, @($clip))
  $total = [double]$clip.OriginalDuration.TotalMilliseconds
  "flipbook video: $([int]$total) ms, read at $Fps frames a second"
  $rows = New-Object System.Collections.Generic.List[string]
  $rows.Add("ms,mark,bar,left,right")
  $frame = 1000.0 / $Fps
  $samples = Join-Path $Out "flipbook-frames"
  New-Item -ItemType Directory -Force $samples | Out-Null
  # The last frame's middle must lie inside the video, or GetThumbnailAsync
  # throws that it is outside the composition's bounds.
  for ($i = 0; $i * $frame + $frame / 2 -lt $total; $i++) {
    # The middle of the frame, so that NearestFrame cannot pick its neighbour.
    $ms = $i * $frame + $frame / 2
    $op = $comp.GetThumbnailAsync([TimeSpan]::FromMilliseconds($ms), 960, 540, [Windows.Media.Editing.VideoFramePrecision]::NearestFrame)
    $img = Wait-Op $op ([Windows.Graphics.Imaging.ImageStream])
    $stream = [System.IO.WindowsRuntimeStreamExtensions]::AsStreamForRead($img)
    $bmp = New-Object System.Drawing.Bitmap $stream
    $mark = $bmp.GetPixel(70, 300); $bar = $bmp.GetPixel(480, 245)
    $left = -1; $right = -1
    for ($x = 180; $x -lt 780; $x++) {
      $p = $bmp.GetPixel($x, 300)
      if ($p.R -gt 180 -and $p.G -lt 90 -and $p.B -lt 90) { if ($left -lt 0) { $left = $x }; $right = $x }
    }
    $rows.Add(("{0:F1},{1:X2}{2:X2}{3:X2},{4:X2}{5:X2}{6:X2},{7},{8}" -f $ms, $mark.R, $mark.G, $mark.B, $bar.R, $bar.G, $bar.B, $left, $right))
    # Every second, a picture to look at.
    if ($i % $Fps -eq 0) { $bmp.Save([string](Join-Path $samples ("{0:D6}.png" -f [int]$ms)), [System.Drawing.Imaging.ImageFormat]::Png) }
    $bmp.Dispose(); $stream.Dispose()
  }
  $rows | Set-Content -Encoding ASCII (Join-Path $Out "flipbook-frames.csv")
}
"wrote $Out"
$results.failures
if ($results.failures.Count -gt 0) { exit 1 }
