# Opens the DrawingML fixtures of issue #1142 in Word and PowerPoint
# through COM: docx/drawingml-<panel>.docx, docx/decorations-<case>.docx
# and pptx/drawingml.pptx. First it runs a self-test: it exports a blank
# document and trivial generated files (selftest/) in several ways, so that a run shows within minutes
# whether Word and PowerPoint export at all and which way works, and then
# exports the fixtures the first way that worked (-SelfTest stops there).
# For each fixture it exports a PDF, which measure.py reads,
# records every shape as the application reads it (place, size, line ends,
# text frame, the children of groups), saves a copy and reads that again.
# Then it makes three edits to decorations files that make Word paginate
# differently from the layout the decorations were sized for, and exports a
# PDF after each. Usage:
#   powershell -File tests/office/probe-drawing.ps1 -Out <directory> [-Timeout 120] [-SelfTest] [-Force]
# then, where Python and Poppler are (the directory can be copied):
#   python tests/office/measure.py <directory>
#
# Each file runs in a job of its own, with a Word or PowerPoint of its own,
# for at most -Timeout seconds. A file that takes longer is recorded as a
# timeout with the step it was on, the Word or PowerPoint the job started is
# ended, and the next file runs. drawing.json is written again after every
# file, so whatever stops the probe leaves the files before it recorded.
# It starts only when neither Word nor PowerPoint is running, and ends every
# Word and PowerPoint process after each job and at the end, so do not use
# either while it runs.
# Where no way of exporting the self-test's minimal document worked, the
# Word fixtures are skipped, unless -Force runs them anyway.
param([Parameter(Mandatory)][string]$Out, [int]$Timeout = 120, [int]$SelfTestTimeout = 60,
      [switch]$SelfTest, [switch]$Force)
$ErrorActionPreference = "Stop"
$here = Split-Path -Parent $MyInvocation.MyCommand.Path
New-Item -ItemType Directory -Force $Out | Out-Null
$Out = (Resolve-Path $Out).Path
$resultsPath = Join-Path $Out "drawing.json"
$results = [ordered]@{ timeout = $Timeout; files = [ordered]@{} }
function Save-Results { $results | ConvertTo-Json -Depth 12 | Set-Content -Encoding utf8 $resultsPath }

# What both kinds of job read: an outline's weight, dash and arrowheads.
$common = @'
function Get-LineInfo($line) {
  try {
    if (-not $line.Visible) { return $null }
    [ordered]@{
      weight = $line.Weight; dash = $line.DashStyle
      begin = @($line.BeginArrowheadStyle, $line.BeginArrowheadWidth, $line.BeginArrowheadLength)
      end = @($line.EndArrowheadStyle, $line.EndArrowheadWidth, $line.EndArrowheadLength)
      transparency = $line.Transparency
    }
  } catch { "$_" }
}
function Step($s) { Set-Content -Encoding utf8 $progress $s }
'@

# One Word document: open it read-only, make the edit if any, export a PDF,
# read its shapes (and a decorations file's lines), save a copy and read the
# copy's shapes. Writes <key>.json beside the PDF.
$wordJob = {
  param($common, $path, $dest, $key, $edit, $progress, $method, $readWrite, $blankText, $userInterval)
  $ErrorActionPreference = "Stop"
  . ([scriptblock]::Create($common))
  function Open-Doc($word, $p) {
    # FileName, ConfirmConversions, ReadOnly, AddToRecentFiles, PasswordDocument,
    # PasswordTemplate, Revert, WritePasswordDocument, WritePasswordTemplate,
    # Format, Encoding, Visible, OpenAndRepair, DocumentDirection, NoEncodingDialog
    $word.Documents.Open([string]$p, $false, $true, $false, "", "", $false, "", "", 0, 0, $false, $false, 0, $true)
  }
  function Get-WordShape($sh) {
    $info = [ordered]@{
      name = $sh.Name; type = $sh.Type; left = $sh.Left; top = $sh.Top
      width = $sh.Width; height = $sh.Height
      relative_h = $sh.RelativeHorizontalPosition; relative_v = $sh.RelativeVerticalPosition
      wrap = $sh.WrapFormat.Type; z = $sh.ZOrderPosition
      fill = $(try { @($sh.Fill.Visible, $sh.Fill.ForeColor.RGB, $sh.Fill.Transparency) } catch { "$_" })
      line = Get-LineInfo $sh.Line
    }
    try { $info.anchor_page = $sh.Anchor.Information(3) } catch {}
    try {
      $a = $sh.Anchor.Paragraphs(1).Range
      $info.anchor_text = $a.Text.Trim().Split(" ")[0]
      $r = $a.Duplicate; $r.Collapse(1); $info.anchor_y = $r.Information(6)
      $info.layout_in_cell = $sh.LayoutInCell
    } catch {}
    try {
      $tf = $sh.TextFrame
      $info.text_frame = [ordered]@{
        margins = @($tf.MarginLeft, $tf.MarginTop, $tf.MarginRight, $tf.MarginBottom)
        autosize = $tf.AutoSize; wordwrap = $tf.WordWrap
      }
      $info.text = $tf.TextRange.Text
      $info.text_math = $tf.TextRange.OMaths.Count
    } catch {}
    if ($sh.Type -eq 6) {
      $children = @()
      foreach ($c in $sh.GroupItems) {
        $children += [ordered]@{
          name = $c.Name; type = $c.Type; left = $c.Left; top = $c.Top
          width = $c.Width; height = $c.Height; line = Get-LineInfo $c.Line
        }
      }
      $info.children = $children
    }
    $info
  }
  function Get-Shapes($doc) {
    $list = @()
    foreach ($sh in $doc.Shapes) { $list += Get-WordShape $sh }
    ,$list
  }
  # Each tagged paragraph (PAGED1, D1L3, ...) with its page and the top of
  # its first line.
  function Get-Lines($doc) {
    $list = @()
    foreach ($p in $doc.Paragraphs) {
      $t = $p.Range.Text.Trim()
      if ($t -match "^(PAGE\w+|\w+L\d+|CASE\w+|\w+A|INSERTED \d) ") {
        $r = $p.Range.Duplicate; $r.Collapse(1)
        $list += [ordered]@{ tag = $Matches[1]; page = $r.Information(3); y = $r.Information(6) }
      }
    }
    ,$list
  }

  $info = [ordered]@{}
  Step "start Word"
  $word = New-Object -ComObject Word.Application
  try {
    $word.Visible = $false
    $word.DisplayAlerts = 0
    $info.app = "Word $($word.Version) build $($word.Build)"
    # No AutoRecover in this Word, which is ended when a job times out: else
    # the user's next Word offers to recover the probe's document. A Word
    # option, which may persist: put back before it quits, and checked and
    # put back by the probe (Restore-AfterJob, and at the end).
    # Put back to the user's interval as read before the run, not this
    # Word's (a Word killed earlier may have left it at 0); and left alone
    # where the user's is not known, as it could not be put back.
    $info.save_interval_found = $word.Options.SaveInterval
    if ($null -ne $userInterval) {
      $info.save_interval_before = $userInterval
      $word.Options.SaveInterval = 0
    } else { $info.save_interval_note = "AutoRecover left on: the user's interval was not read before the run" }
    $info.method = $method; $info.read_write = [bool]$readWrite
    if ($key -like "selftest*") {
      $info.com_addins = @(foreach ($a in $word.COMAddIns) { "$($a.Description) [$($a.ProgID)] connected: $($a.Connect)" })
    }
    Step "open"
    if (-not $path) {
      $doc = $word.Documents.Add()
      if ($blankText) { [void]$doc.Content.InsertAfter("Self-test: one paragraph of text.") }
    } elseif ($readWrite) {
      # A copy of its own, opened for editing rather than read-only.
      $source = [string](Join-Path $dest "$key.source.docx")
      Copy-Item $path $source -Force
      $doc = $word.Documents.Open($source, $false, $false, $false)
    } else {
      $doc = Open-Doc $word $path
    }
    if ($edit) {
      Step "edit"; & ([scriptblock]::Create($edit)) $doc
      # Paginated again, so that the pages read below are the PDF's.
      Step "repaginate"; $doc.Repaginate()
    }
    Step "export ($method)"
    $clock = [Diagnostics.Stopwatch]::StartNew()
    # Every path given to Word is cast to [string]: Join-Path returns a
    # PSObject-wrapped string, and Word's SaveAs2 and ExportAsFixedFormat
    # wait forever on one (#1142, found on Word 16.0 build 20527).
    $pdf = [string](Join-Path $dest "$key.pdf")
    # The ways of exporting (#1142), kept as a self-test of the machine.
    switch ($method) {
      "saveas" { $doc.SaveAs2($pdf, 17) }  # wdFormatPDF
      "export" { $doc.ExportAsFixedFormat($pdf, 17) }  # wdExportFormatPDF
      "export-visible" {
        # A Word with a window, the document's own included, as by hand.
        $word.Visible = $true
        try { $doc.Windows(1).Visible = $true } catch {}
        $doc.ExportAsFixedFormat($pdf, 17)
      }
      "export-nopdfmaker" {
        # PDFMaker disconnected in this Word; the probe restores its
        # LoadBehavior in the registry should Word store the change.
        $info.disconnected = @()
        foreach ($a in $word.COMAddIns) {
          if ($a.ProgID -like "PDFMaker*" -and $a.Connect) { $a.Connect = $false; $info.disconnected += $a.ProgID }
        }
        $doc.ExportAsFixedFormat($pdf, 17)
      }
      "export-full" {
        # Every argument given: OutputFileName, ExportFormat, OpenAfterExport,
        # OptimizeFor (print), Range (all), From, To, Item (content),
        # IncludeDocProps, KeepIRM, CreateBookmarks (none), DocStructureTags,
        # BitmapMissingFonts, UseISO19005_1.
        $doc.ExportAsFixedFormat($pdf, 17, $false, 0, 0, 1, 1, 0, $false, $true, 0, $true, $true, $false)
      }
      "export-quiet" {
        # No background saving or printing in this Word, alerts off (as in
        # every job). These are Word's own options, which may persist: put
        # back here, and checked and put back by the probe after the job.
        $info.options_before = [ordered]@{
          background_save = $word.Options.BackgroundSave; print_background = $word.Options.PrintBackground
        }
        try {
          $word.Options.BackgroundSave = $false
          $word.Options.PrintBackground = $false
          $doc.ExportAsFixedFormat($pdf, 17)
        } finally {
          $word.Options.BackgroundSave = $info.options_before.background_save
          $word.Options.PrintBackground = $info.options_before.print_background
        }
      }
      "xps" { $doc.ExportAsFixedFormat([string](Join-Path $dest "$key.xps"), 18) }  # wdExportFormatXPS
      default { throw "unknown way of exporting: $method" }
    }
    $info.export_seconds = [math]::Round($clock.Elapsed.TotalSeconds, 1)
    # Only now is the file whole; the probe keeps it whatever comes after.
    Set-Content -Encoding ascii (Join-Path $dest "$key.exported") ""
    if ($key -like "selftest*") { throw "selftest-done" }
    Step "read shapes"
    $info.pages = $doc.ComputeStatistics(2)
    $info.shapes = Get-Shapes $doc
    if ($key -like "decorations*") { $info.lines = Get-Lines $doc }
    if (-not $edit) {
      Step "save copy"
      $copy = [string](Join-Path $dest "$key.roundtrip.docx")
      $doc.SaveAs2($copy, 16)  # wdFormatDocumentDefault
      $doc.Close(0)
      Step "reopen copy"
      $doc = Open-Doc $word $copy
      $info.roundtrip_shapes = Get-Shapes $doc
    }
    $doc.Close(0)
  } catch {
    if ("$($_.Exception.Message)" -ne "selftest-done") { $info.error = "$($_.Exception.Message)" }
  } finally {
    try { if ($null -ne $info.save_interval_before) { $word.Options.SaveInterval = $info.save_interval_before } } catch {}
    try { $doc.Close(0) } catch {}
    # Quit's arguments are by reference, which PowerShell cannot pass as
    # numbers ("Use [ref]"); with alerts off and the document closed, Quit()
    # asks nothing.
    try { $word.Quit() } catch {}
  }
  Step "done"
  $info | ConvertTo-Json -Depth 10 | Set-Content -Encoding utf8 (Join-Path $dest "$key.json")
}

# The deck: export a PDF and PNGs, read every shape, save a copy and read it.
$pptJob = {
  # The same arguments as a Word job's, as Invoke-File passes one list;
  # PowerPoint uses neither $method, $readWrite, $blankText nor $userInterval.
  param($common, $path, $dest, $key, $edit, $progress, $method, $readWrite, $blankText, $userInterval)
  $ErrorActionPreference = "Stop"
  . ([scriptblock]::Create($common))
  function Get-PptShape($s) {
    $info = [ordered]@{
      name = $s.Name; type = $s.Type; left = $s.Left; top = $s.Top
      width = $s.Width; height = $s.Height; line = Get-LineInfo $s.Line
      fill = $(try { @($s.Fill.Visible, $s.Fill.Type, $s.Fill.Transparency) } catch { "$_" })
    }
    if ($s.HasTextFrame) {
      $tf = $s.TextFrame2
      $t = $tf.TextRange
      $info.text = $t.Text
      $info.text_frame = [ordered]@{
        margins = @($tf.MarginLeft, $tf.MarginTop, $tf.MarginRight, $tf.MarginBottom)
        autosize = $tf.AutoSize; wordwrap = $tf.WordWrap
        bounds = @($t.BoundLeft, $t.BoundTop, $t.BoundWidth, $t.BoundHeight)
      }
    }
    if ($s.Type -eq 6) {
      $children = @()
      foreach ($c in $s.GroupItems) { $children += Get-PptShape $c }
      $info.children = $children
    }
    $info
  }
  function Get-Deck($pres) {
    $slides = @()
    foreach ($slide in $pres.Slides) {
      $shapes = @()
      foreach ($s in $slide.Shapes) { $shapes += Get-PptShape $s }
      $slides += [ordered]@{ index = $slide.SlideIndex; shapes = $shapes }
    }
    ,$slides
  }

  $info = [ordered]@{}
  Step "start PowerPoint"
  $pp = New-Object -ComObject PowerPoint.Application
  try {
    $info.app = "PowerPoint $($pp.Build)"
    Step "open"
    # FileName, ReadOnly, Untitled, WithWindow
    $pres = $pp.Presentations.Open($path, -1, 0, 0)
    $copy = Join-Path $dest "$key.roundtrip.pptx"
    if ($key -notlike "selftest*") {
      Step "export PNG"
      $dir = Join-Path $dest $key
      New-Item -ItemType Directory -Force $dir | Out-Null
      foreach ($slide in $pres.Slides) { $slide.Export((Join-Path $dir "slide$($slide.SlideIndex).png"), "PNG", 1920, 1080) }
      Step "read shapes"
      $info.slides = Get-Deck $pres
      Step "save copy"
      $pres.SaveCopyAs($copy)
    }
    # The PDF last: PowerShell cannot pass ExportAsFixedFormat's enum
    # argument (the first run failed so), and SaveAs leaves the
    # presentation named after the PDF.
    Step "export PDF"
    $clock = [Diagnostics.Stopwatch]::StartNew()
    # Its own failure, so that the round trip below is still read.
    try {
      $pres.SaveAs((Join-Path $dest "$key.pdf"), 32)  # ppSaveAsPDF
      $info.export_seconds = [math]::Round($clock.Elapsed.TotalSeconds, 1)
      Set-Content -Encoding ascii (Join-Path $dest "$key.exported") ""
    } catch { $info.pdf_error = "$($_.Exception.Message)" }
    $pres.Close()
    if ($key -notlike "selftest*") {
      Step "reopen copy"
      $pres = $pp.Presentations.Open($copy, -1, 0, 0)
      $info.roundtrip_slides = Get-Deck $pres
      $pres.Close()
    }
  } catch {
    $info.error = "$($_.Exception.Message)"
  } finally {
    try { $pres.Close() } catch {}
    try { $pp.Quit() } catch {}
  }
  Step "done"
  $info | ConvertTo-Json -Depth 10 | Set-Content -Encoding utf8 (Join-Path $dest "$key.json")
}

# Waits for Word and PowerPoint to exit after Quit, which can take some
# seconds (and a Word can still be writing its options), up to ten: at
# least two, so that one started late by DCOM has shown up.
function Wait-OfficeExit {
  Start-Sleep -Seconds 2
  for ($i = 0; $i -lt 16 -and @(Get-Process WINWORD, POWERPNT -ErrorAction SilentlyContinue).Count -gt 0; $i++) {
    Start-Sleep -Milliseconds 500
  }
}
# Ends the job of a fresh Word that reads or sets options: lets a Word that
# quit exit, or after a timeout ends Word and waits for one started late.
# Returns whether a Word had to be ended (timed out, or still there), as it
# may not have written its options; such a Word is not an export's, so it
# does not count as one ended early ($wordKilled).
function Stop-WordJob($done) {
  $ended = -not $done
  if ($done) { Wait-OfficeExit } else { Stop-Office; Start-Sleep -Seconds 2 }
  if (@(Get-Process WINWORD -ErrorAction SilentlyContinue).Count -gt 0) { $ended = $true }
  Stop-Office
  $ended
}
# Every Word and PowerPoint process. The probe starts only when none is
# running, so these are the ones its jobs started.
function Stop-Office {
  Get-Process WINWORD, POWERPNT -ErrorAction SilentlyContinue | Stop-Process -Force -ErrorAction SilentlyContinue
}

# Runs one file's job for at most $limit seconds, records the result and
# returns it. Its messages go to the console, not to what it returns.
function Invoke-File($key, $block, $path, $edit = "", $method = "export",
                     $readWrite = $false, $blankText = $false, $limit = $Timeout) {
  Write-Host "$key ..."
  # Whether a Word was ended since Word's options were last checked, which
  # the self-test's batches do only once after each.
  $afterKilled = [bool]$script:wordKilled
  # Before the job: a run stopped during it must still put the options back.
  # Every Word job turns AutoRecover off in its Word; a quiet one more.
  if ($block -eq $wordJob) { $script:wordOptionsTouched = $true }
  $progress = Join-Path $Out "$key.progress.txt"
  $json = Join-Path $Out "$key.json"
  $pdf = Join-Path $Out "$key.pdf"
  # Nothing of an earlier run into the same directory may pass for this one.
  Remove-Item -ErrorAction SilentlyContinue $progress, $json, $pdf, (Join-Path $Out "$key.xps"),
    (Join-Path $Out "$key.exported"), (Join-Path $Out "$key.screen.png"),
    (Join-Path $Out "$key.roundtrip.*"), (Join-Path $Out "$key.source.docx")
  $userInterval = if ($null -ne $script:wordBefore -and $null -eq $script:wordBefore.error) { $script:wordBefore.save_interval } else { $null }
  $job = Start-Job -ScriptBlock $block -ArgumentList $common, $path, $Out, $key, $edit, $progress,
    $method, $readWrite, $blankText, $userInterval
  $finished = Wait-Job $job -Timeout $limit
  $step = try { (Get-Content $progress -Raw -ErrorAction Stop).Trim() } catch { "not started" }
  if ($null -eq $finished) {
    # What Word shows while it waits, before it is ended.
    $windows = Get-OfficeWindows
    Write-Host "  windows of Office at the timeout:"
    foreach ($w in $windows) { Write-Host "    $w" }
    if ($method -eq "export-visible") {
      $shot = Join-Path $Out "$key.screen.png"
      try {
        Add-Type -AssemblyName System.Windows.Forms, System.Drawing
        $area = [System.Windows.Forms.SystemInformation]::VirtualScreen
        $bmp = New-Object System.Drawing.Bitmap $area.Width, $area.Height
        $g = [System.Drawing.Graphics]::FromImage($bmp)
        $g.CopyFromScreen($area.Left, $area.Top, 0, 0, $bmp.Size)
        $bmp.Save($shot, [System.Drawing.Imaging.ImageFormat]::Png)
        $g.Dispose(); $bmp.Dispose()
        Write-Host "  took a screenshot of the desktop: $shot (leave it out of what you send if it shows anything private)"
      } catch { Write-Host "  could not take a screenshot: $_" }
    }
    # Word first: Stop-Job waits for the blocked COM call to return, which
    # it does only once Word is gone (the third run took 3 minutes a timeout).
    Stop-Office
    Stop-Job $job
    $entry = [ordered]@{ timeout = $limit; step = $step; method = $method; read_write = $readWrite; windows = $windows }
    Write-Host "  timeout after $limit s, at: $step"
  } elseif (Test-Path $json) {
    $entry = Get-Content $json -Raw | ConvertFrom-Json
    if ($entry.error) { Write-Host "  error: $($entry.error)" }
  } else {
    $why = try { Receive-Job $job 2>&1 | Out-String } catch { "$_" }
    $entry = [ordered]@{ error = "the job wrote no results: $why".Trim(); step = $step }
    Write-Host "  $($entry.error)"
  }
  Remove-Job $job -Force
  # End any Word or PowerPoint still there: one that timed out (even while
  # starting) or outlived Quit. None ran when the probe started, so every
  # one is the probe's.
  Wait-OfficeExit
  # A Word that did not finish its job with its results, or outlived Quit,
  # is ended before its job put the AutoRecover interval back.
  if ($block -eq $wordJob -and (-not (Test-Path $json) -or @(Get-Process WINWORD -ErrorAction SilentlyContinue).Count -gt 0)) {
    $script:wordKilled = $true
  }
  Stop-Office
  # A PDF that a killed or failed export may have left half written.
  $xps = Join-Path $Out "$key.xps"
  # A file the export did not finish, which the job marks once it has: a
  # later step's failure or timeout keeps it. The read-write way's scratch
  # copy goes too.
  $marker = Join-Path $Out "$key.exported"
  if (-not (Test-Path $marker)) { Remove-Item -ErrorAction SilentlyContinue $pdf, $xps }
  Remove-Item -ErrorAction SilentlyContinue $marker, (Join-Path $Out "$key.source.docx")
  # A way of exporting works only if it wrote a file (a PDF, or XPS).
  $wrote = ((Test-Path $pdf) -and ((Get-Item $pdf).Length -gt 0)) -or
           ((Test-Path $xps) -and ((Get-Item $xps).Length -gt 0))
  if ($null -ne $entry.export_seconds) { Write-Host "  exported in $($entry.export_seconds) s$(if (-not $wrote) { ', but wrote no file' })" }
  # The entry is a dictionary (a timeout, a failed job) or the job's JSON.
  if ($entry -is [Collections.IDictionary]) { $entry["wrote_file"] = $wrote }
  else { $entry | Add-Member -Force -NotePropertyName wrote_file -NotePropertyValue $wrote }
  if ($block -eq $wordJob) {
    if ($entry -is [Collections.IDictionary]) { $entry["after_killed_word"] = $afterKilled }
    else { $entry | Add-Member -Force -NotePropertyName after_killed_word -NotePropertyValue $afterKilled }
  }
  $results.files[$key] = $entry
  Save-Results
  $entry
}

$docx = Join-Path $here "docx"
# Word or PowerPoint already running would be shared with the probe's jobs
# (PowerPoint runs once per session) and ended with them: refuse.
$running = @(Get-Process WINWORD, POWERPNT -ErrorAction SilentlyContinue)
if ($running) {
  Write-Host "Close Word and PowerPoint first ($(($running | ForEach-Object { $_.ProcessName }) -join ', ') running); the probe ends every Word and PowerPoint it finds when a job is done."
  exit 2
}
# What a way of exporting may change outside the probe, read before the
# self-test and put back after each job and at the end: PDFMaker's
# LoadBehavior, should Word store a disconnect there.
$watched = @(
  @("HKCU:\Software\Microsoft\Office\Word\Addins\PDFMaker.OfficeAddin", "LoadBehavior"),
  @("HKCU:\Software\Microsoft\Office\16.0\Word\Addins\PDFMaker.OfficeAddin", "LoadBehavior"),
  @("HKLM:\Software\Microsoft\Office\Word\Addins\PDFMaker.OfficeAddin", "LoadBehavior"),
  @("HKLM:\Software\WOW6432Node\Microsoft\Office\Word\Addins\PDFMaker.OfficeAddin", "LoadBehavior"))
# Where Word lists add-ins that failed or crashed, which a Word ended while
# an add-in runs could add to; the probe ends Word after every job.
$resiliency = "HKCU:\Software\Microsoft\Office\16.0\Word\Resiliency"
$resiliencyKeys = @("DisabledItems", "StartupItems", "CrashingAddinList")
function Get-RegState {
  $state = [ordered]@{}
  foreach ($w in $watched) {
    $k, $n = $w
    $state["$k\$n"] = if (Test-Path $k) {
      $v = (Get-ItemProperty $k -ErrorAction SilentlyContinue).$n
      if ($null -eq $v) { "key, no value" } else { $v }
    } else { "no key" }
  }
  $state
}
function Get-ResiliencyItems {
  # Each list's value names, as "list\name", a list even of none or one.
  $names = @()
  foreach ($sub in $resiliencyKeys) {
    $k = Join-Path $resiliency $sub
    if (Test-Path $k) { $names += @((Get-Item $k).GetValueNames() | ForEach-Object { "$sub\$_" }) }
  }
  ,$names
}
# What a fresh Word reports, read-only: its version, printer, the options
# a quiet export changes, and its COM add-ins with PDFMaker's connection
# (wherever Office keeps that, this is what the user's next Word will do).
function Get-WordInfo {
  $job = Start-Job -ScriptBlock {
    $word = New-Object -ComObject Word.Application
    try {
      $word.DisplayAlerts = 0
      $i = [ordered]@{
        version = "$($word.Version) build $($word.Build)"
        active_printer = "$($word.ActivePrinter)"
        background_save = $word.Options.BackgroundSave
        print_background = $word.Options.PrintBackground
        save_interval = $word.Options.SaveInterval
        com_addins = @(foreach ($a in $word.COMAddIns) { "$($a.Description) [$($a.ProgID)] connected: $($a.Connect)" })
      }
      $i.pdfmaker = (@($i.com_addins | Where-Object { $_ -like "*PDFMaker*" }) -join "; ")
      if (-not $i.pdfmaker) { $i.pdfmaker = "no PDFMaker add-in" }
      $i | ConvertTo-Json -Depth 4
    } finally { try { $word.Quit() } catch {} }
  }
  $done = Wait-Job $job -Timeout 60
  $info = if ($done) {
    try { "$(Receive-Job $job)" | ConvertFrom-Json } catch { [pscustomobject]@{ error = "could not read: $_" } }
  } else { [pscustomobject]@{ error = "could not read: Word did not answer in 60 s" } }
  # Word first, as in Invoke-File: removing a job blocked in a COM call
  # waits until Word is gone.
  $ended = Stop-WordJob $done
  Remove-Job $job -Force
  if ($ended -and $null -eq $info.error) { $info | Add-Member -Force -NotePropertyName ended_early -NotePropertyValue $true }
  $info
}
# Puts Word's options back to what they were before the run, if a quiet
# export left them changed.
function Restore-WordOptions($now) {
  if ($null -eq $script:wordBefore) { return }  # not read yet: nothing to compare with
  if ($null -ne $script:wordBefore.error) {
    # Nothing to put back to: say so once.
    if (-not $script:optionsUnknownNoted) {
      $script:optionsUnknownNoted = $true
      $msg = "COULD NOT CHECK Word's BackgroundSave, PrintBackground and AutoRecover interval (not read before the run: $($script:wordBefore.error)); check them in Word's Options > Advanced and > Save"
      Write-Host $msg; $script:restored += $msg; $results.settings_restored = $script:restored
    }
    return
  }
  # Read before; read now, or not readable now, so put back to be sure.
  if ($null -eq $now.error -and $now.background_save -eq $script:wordBefore.background_save -and
      $now.print_background -eq $script:wordBefore.print_background -and
      $now.save_interval -eq $script:wordBefore.save_interval) { return }
  $job = Start-Job -ArgumentList $script:wordBefore.background_save, $script:wordBefore.print_background, $script:wordBefore.save_interval -ScriptBlock {
    param($save, $print, $interval)
    $word = New-Object -ComObject Word.Application
    try {
      $word.DisplayAlerts = 0
      $word.Options.BackgroundSave = $save
      $word.Options.PrintBackground = $print
      $word.Options.SaveInterval = $interval
    } finally { try { $word.Quit() } catch {} }
  }
  $done = Wait-Job $job -Timeout 60
  # A Word that quit is let exit, as it writes its options then; one that
  # had to be ended shows in the re-read below.
  $setterEnded = Stop-WordJob $done
  Remove-Job $job -Force
  # Read again: say restored only if it is.
  $check = Get-WordInfo
  if ($null -eq $check.error -and $check.background_save -eq $script:wordBefore.background_save -and
      $check.print_background -eq $script:wordBefore.print_background -and
      $check.save_interval -eq $script:wordBefore.save_interval) {
    $msg = if ($null -ne $now.error) {
      "set Word's BackgroundSave, PrintBackground and AutoRecover interval to $($script:wordBefore.background_save), $($script:wordBefore.print_background) and $($script:wordBefore.save_interval), as before the run, to be sure (they could not be read after the job: $($now.error))"
    } else {
      "restored Word's BackgroundSave, PrintBackground and AutoRecover interval to $($script:wordBefore.background_save), $($script:wordBefore.print_background) and $($script:wordBefore.save_interval)"
    }
  } else {
    $why = @(@($now.error, $check.error, $(if ($setterEnded) { "the Word that set them had to be ended" })) | Where-Object { $_ }) -join "; "
    $msg = "COULD NOT RESTORE Word's BackgroundSave, PrintBackground and AutoRecover interval to $($script:wordBefore.background_save), $($script:wordBefore.print_background) and $($script:wordBefore.save_interval) (now $($check.background_save), $($check.print_background) and $($check.save_interval)$(if ($why) { "; $why" })); set them in Word's Options > Advanced and > Save"
  }
  Write-Host $msg; $script:restored += $msg
  $results.settings_restored = $script:restored
}
# Word's options, checked and put back once a Word job has run (each turns
# AutoRecover off in its Word, and a quiet export more).
function Restore-WordOptionsIfChanged {
  if (-not $script:wordOptionsTouched) { return }
  try {
    $now = if ($null -ne $script:wordBefore -and $null -eq $script:wordBefore.error) { Get-WordInfo } else { $null }
    Restore-WordOptions $now
  } catch {
    $msg = "COULD NOT RESTORE (Word's options): $($_.Exception.Message); check BackgroundSave, PrintBackground (Options > Advanced) and AutoRecover (Options > Save) in Word"
    Write-Host $msg; $script:restored += $msg; $results.settings_restored = $script:restored
  }
}
# What a job may have changed, put back after it: the registry and Word's
# resiliency lists always; Word's options (the AutoRecover interval every
# Word job turns off, and a quiet export's two more) after a quiet export or
# after a Word ended before its job could put them back (a timeout, a job
# that wrote no results, a Word that outlived Quit), or with -Defer once
# after a batch of jobs; and the registry and lists again, for anything the
# Words that check the options changed (one ended while loading an add-in
# can list it as disabled).
function Restore-AfterJob($method, [switch]$Defer) {
  Restore-Settings
  # -Defer leaves a killed Word's options to one check after a batch of jobs.
  if ($method -eq "export-quiet" -or ($script:wordKilled -and -not $Defer)) {
    $script:wordKilled = $false
    Restore-WordOptionsIfChanged
    Restore-Settings
  }
}
# Windows' printers, read-only.
function Get-Printers {
  try {
    @(Get-CimInstance Win32_Printer -ErrorAction Stop | ForEach-Object {
      "$($_.Name)$(if ($_.Default) { ' (default)' }) status $($_.PrinterStatus)$(if ($_.WorkOffline) { ', offline' })"
    })
  } catch { @("could not read: $_") }
}
# Every top-level window of a process, with the text of its controls: a
# dialog Word shows (visible or not) while an export waits.
# Compiled once; a failure leaves the window list empty, not the probe stopped.
try {
Add-Type -TypeDefinition @'
using System;
using System.Collections.Generic;
using System.Runtime.InteropServices;
using System.Text;
public static class FolioWindows {
  delegate bool EnumProc(IntPtr h, IntPtr l);
  [DllImport("user32.dll")] static extern bool EnumWindows(EnumProc f, IntPtr l);
  [DllImport("user32.dll")] static extern bool EnumChildWindows(IntPtr p, EnumProc f, IntPtr l);
  [DllImport("user32.dll")] static extern uint GetWindowThreadProcessId(IntPtr h, out uint pid);
  [DllImport("user32.dll", CharSet = CharSet.Unicode)] static extern int GetWindowText(IntPtr h, StringBuilder s, int n);
  [DllImport("user32.dll", CharSet = CharSet.Unicode)] static extern int GetClassName(IntPtr h, StringBuilder s, int n);
  [DllImport("user32.dll")] static extern bool IsWindowVisible(IntPtr h);
  [DllImport("user32.dll")] static extern bool GetWindowRect(IntPtr h, out RECT r);
  // So that a screenshot covers the whole desktop at any display scaling.
  [DllImport("user32.dll")] public static extern bool SetProcessDPIAware();
  [StructLayout(LayoutKind.Sequential)] struct RECT { public int Left, Top, Right, Bottom; }
  static string Text(IntPtr h) { var s = new StringBuilder(512); GetWindowText(h, s, 512); return s.ToString(); }
  static string Class(IntPtr h) { var s = new StringBuilder(256); GetClassName(h, s, 256); return s.ToString(); }
  public static List<string> Of(uint pid) {
    var found = new List<string>();
    EnumWindows((h, l) => {
      uint p; GetWindowThreadProcessId(h, out p);
      if (p != pid) return true;
      string title = Text(h);
      bool visible = IsWindowVisible(h);
      if (title.Length == 0 && !visible) return true;
      RECT r; GetWindowRect(h, out r);
      var controls = new List<string>();
      EnumChildWindows(h, (c, l2) => {
        string t = Text(c);
        if (t.Length > 0) controls.Add(Class(c) + ": " + t);
        return true;
      }, IntPtr.Zero);
      found.Add(string.Format("'{0}' [{1}] {2} {3}x{4} at {5},{6}{7}", title, Class(h),
        visible ? "visible" : "hidden", r.Right - r.Left, r.Bottom - r.Top, r.Left, r.Top,
        controls.Count > 0 ? " | " + string.Join(" | ", controls) : ""));
      return true;
    }, IntPtr.Zero);
    return found;
  }
}
'@
  # Once, before any window is listed or screen taken, so that sizes are in
  # one unit (physical pixels) and a screenshot covers the whole desktop.
  try { [void][FolioWindows]::SetProcessDPIAware() } catch { Write-Host "note: could not make the probe DPI-aware (screenshots may be cut): $_" }
} catch { Write-Host "note: cannot list windows at a timeout: $_" }
function Get-OfficeWindows {
  $list = @()
  foreach ($proc in @(Get-Process WINWORD, POWERPNT -ErrorAction SilentlyContinue)) {
    try { $list += @([FolioWindows]::Of([uint32]$proc.Id) | ForEach-Object { "$($proc.ProcessName) $($proc.Id): $_" }) }
    catch { $list += "$($proc.ProcessName) $($proc.Id): could not list windows: $_" }
  }
  ,$list
}
$regBefore = $null; $resiliencyBefore = $null; $wordBefore = $null
$wordOptionsTouched = $false; $optionsUnknownNoted = $false; $wordKilled = $false
$restored = @()
function Restore-Settings {
  if ($null -eq $script:regBefore) { return }  # nothing read yet, so nothing to put back
  foreach ($part in "Restore-Registry", "Restore-ResiliencyItems") {
    try { & $part } catch {
      $msg = "COULD NOT RESTORE ($part): $($_.Exception.Message); compare with settings_before in drawing.json"
      Write-Host $msg; $script:restored += $msg
    }
  }
  $results.settings_restored = $script:restored
}
function Restore-Registry {
  # HKCU is the user's own: put back exactly what was there. HKLM needs an
  # administrator; a change there is only reported.
  $now = Get-RegState
  foreach ($w in $watched) {
    $k, $n = $w
    $id = "$k\$n"
    if ("$($now[$id])" -eq "$($regBefore[$id])") { continue }
    if ($k -like "HKCU:*") {
      $was = $regBefore[$id]
      if ($was -eq "no key") { Remove-Item $k -Recurse -Force }
      elseif ($was -eq "key, no value") { Remove-ItemProperty $k -Name $n -Force }
      else {
        # New-Item -Force would replace an existing key and its other values.
        if (-not (Test-Path $k)) { New-Item $k | Out-Null }
        Set-ItemProperty $k -Name $n -Value $was -Type DWord
      }
      $msg = "restored $id from $($now[$id]) to $was"
    } else {
      $msg = "CHANGED and not restored (needs an administrator): $id $($regBefore[$id]) -> $($now[$id])"
    }
    Write-Host $msg; $script:restored += $msg
  }
}
function Restore-ResiliencyItems {
  if ($null -eq $script:resiliencyBefore) { return }  # not read yet: nothing to compare with
  foreach ($entry in (Get-ResiliencyItems)) {
    if ($resiliencyBefore -notcontains $entry) {
      $sub, $name = $entry -split "\\", 2
      Remove-ItemProperty (Join-Path $resiliency $sub) -Name $name -Force
      $msg = "removed $entry, which Word added to its resiliency lists during the run"
      Write-Host $msg; $script:restored += $msg
    }
  }
}

try {

# Nothing an earlier run into the same directory left may pass for this run's.
foreach ($pattern in "selftest-*", "drawingml-*", "decorations-*") {
  Remove-Item -Recurse -Force -ErrorAction SilentlyContinue (Join-Path $Out $pattern)
}
Remove-Item -ErrorAction SilentlyContinue $resultsPath

$regBefore = Get-RegState
$resiliencyBefore = Get-ResiliencyItems
$wordBefore = Get-WordInfo
$printers = Get-Printers
$results.settings_before = [ordered]@{
  registry = $regBefore; word_resiliency_items = $resiliencyBefore; word = $wordBefore
  printers = $printers
  # Unknown (null) where the printers could not be read.
  print_to_pdf = if ($printers -like "could not read*") { $null } else { [bool]($printers | Where-Object { $_ -like "Microsoft Print to PDF*" }) }
  xps_writer = if ($printers -like "could not read*") { $null } else { [bool]($printers | Where-Object { $_ -like "Microsoft XPS Document Writer*" }) }
}
Save-Results
Write-Host "settings before: $(($regBefore.GetEnumerator() | ForEach-Object { "$($_.Key) = $($_.Value)" }) -join '; ')"
Write-Host "  entries in Word's resiliency lists: $($resiliencyBefore.Count)"
if ($wordBefore.error) { Write-Host "  Word: $($wordBefore.error)" }
else {
  Write-Host "  Word $($wordBefore.version); ActivePrinter: $($wordBefore.active_printer); BackgroundSave: $($wordBefore.background_save); PrintBackground: $($wordBefore.print_background); AutoRecover every $($wordBefore.save_interval) min"
  Write-Host "  COM add-ins: $($wordBefore.com_addins -join '; ')"
}
Write-Host "  printers: $($printers -join '; ')"
if ($null -eq $wordBefore.error -and "$($wordBefore.save_interval)" -eq "0") {
  $results.settings_before.autorecover_off_before = $true
  Save-Results
  Write-Host "  AutoRecover was off in Word before the run (perhaps left so by an earlier run that was killed) and is kept off: if you did not turn it off, set it in Word's Options > Save"
}
if ($wordBefore.error) {
  Write-Host "  Word's options were not read, so the probe leaves AutoRecover on in its Words: a Word ended at a timeout may leave the next Word offering to recover the probe's document, which can be discarded"
}
# The self-test: which way, if any, does Word export? Each way on a blank
# document with a line of text, then the first that works, in the order
# below (no side effects first), on selftest-minimal.docx. The third run
# (December 2026) timed out every plain ExportAsFixedFormat and SaveAs2,
# read-only and read-write, and on a blank document too, with Acrobat's
# PDFMaker loaded in Word.
$selftestDir = Join-Path $here "selftest"
$minimal = Join-Path $selftestDir "selftest-minimal.docx"
$ways = [ordered]@{}
"self-test (at most $SelfTestTimeout s each)"
# Without side effects first: the ways that change a setting for their own
# Word (Word's options, the add-in's state), each put back, and a format
# measure.py cannot read come last. Printing to Microsoft Print to PDF is left out: it
# sets Windows' default printer, which under "Let Windows manage my default
# printer" cannot be reliably put back.
$wayList = @("export-visible", "export-full", "export", "saveas", "export-quiet", "export-nopdfmaker", "xps")
foreach ($way in $wayList) {
  $e = Invoke-File "selftest-blank-$way" $wordJob "" -method $way -blankText $true -limit $SelfTestTimeout
  Restore-AfterJob $way -Defer
  $ways[$way] = [bool]($e.wrote_file -and -not ($e.timeout -or $e.error))
}
# Once for the batch: Word's options, should a Word ended above have left
# them changed.
Restore-AfterJob ""
[void](Invoke-File "selftest-pptx" $pptJob (Join-Path $selftestDir "selftest.pptx") -limit $SelfTestTimeout)

$chosen = $null
foreach ($way in $ways.Keys) {
  if (-not $ways[$way]) { continue }
  $e = Invoke-File "selftest-minimal-$way" $wordJob $minimal -method $way -limit $SelfTestTimeout
  Restore-AfterJob $way -Defer
  if ($e.wrote_file -and -not ($e.timeout -or $e.error)) { $chosen = @{ method = $way; rw = $false }; break }
}
Restore-AfterJob ""
if ($chosen) {
  $results.word_way = [ordered]@{ method = $chosen.method; read_write = $false }
  "Word exports selftest-minimal.docx by $($chosen.method); the fixtures go that way"
  if ($chosen.method -eq "xps") { "  (XPS, not PDF: measure.py reads PDFs, so convert the XPS files first)" }
} else {
  $results.word_way = $null
  "Word exported no way. The fallback is for the user to decide: turn off Acrobat PDFMaker in Word (File > Options > Add-ins > COM Add-ins) for the run, then run the probe again."
}
Save-Results
if ($SelfTest) { "self-test only: stopping here"; return }

$runWord = $chosen -or $Force
if (-not $chosen) {
  $chosen = @{ method = "saveas"; rw = $true }
  if ($Force) { $results.word_way = [ordered]@{ method = "saveas"; read_write = $true; forced = $true }; Save-Results }
}
if ($runWord) {
  foreach ($f in @(Get-ChildItem $docx -Filter "drawingml-*.docx") + @(Get-ChildItem $docx -Filter "decorations-*.docx")) {
    [void](Invoke-File $f.BaseName $wordJob $f.FullName -method $chosen.method -readWrite $chosen.rw)
    Restore-AfterJob $chosen.method
  }
} else {
  "skipping the Word fixtures (-Force runs them anyway)"
}

# Word paginating differently from the layout the decorations were sized
# for: each edit on a fresh copy, then a PDF.
$edits = [ordered]@{
  # Three lines before the D1 block, which move it down.
  "decorations-D1-insert-before" = @("decorations-D1", @'
param($doc)
foreach ($p in $doc.Paragraphs) {
  if ($p.Range.Text -match "^CASED1 ") {
    # Each new paragraph lands directly before CASED1, below the last.
    foreach ($k in 1, 2, 3) { $p.Range.InsertParagraphBefore(); $p.Previous().Range.InsertBefore("INSERTED $k") }
    break
  }
}
'@)
  # The first line of the D1 block grows to three lines, the block taller than its decoration.
  "decorations-D1-lengthen" = @("decorations-D1", @'
param($doc)
foreach ($p in $doc.Paragraphs) {
  if ($p.Range.Text -match "^D1L1 ") {
    $r = $p.Range.Duplicate; [void]$r.MoveEnd(1, -1); $r.Collapse(0)
    $r.InsertAfter(" followed by a sentence long enough to wrap this line of the block onto a second line and then onto a third line")
    break
  }
}
'@)
  # Two filler lines fewer before the S1 block, so that six of its lines
  # fit on the first page, where its decorations were sized for four.
  "decorations-S1-delete-before" = @("decorations-S1", @'
param($doc)
foreach ($tag in "S1F1", "S1F2") {
  foreach ($p in $doc.Paragraphs) { if ($p.Range.Text -match "^$tag ") { [void]$p.Range.Delete(); break } }
}
'@)
}
if ($runWord) {
  foreach ($key in $edits.Keys) {
    $file, $edit = $edits[$key]
    [void](Invoke-File $key $wordJob (Join-Path $docx "$file.docx") $edit -method $chosen.method -readWrite $chosen.rw)
    Restore-AfterJob $chosen.method
  }
}

[void](Invoke-File "drawingml-pptx" $pptJob (Join-Path $here "pptx\drawingml.pptx"))

} finally {
  # Every Word and PowerPoint the probe started, whatever stopped it, and
  # the settings a way of exporting may have changed.
  Stop-Office
  Restore-Settings
  if ($null -ne $wordBefore) {
  $wordAfter = Get-WordInfo
  if ($wordOptionsTouched) {
    try { Restore-WordOptions $wordAfter } catch {
      $msg = "COULD NOT RESTORE (Word's options): $($_.Exception.Message); check BackgroundSave, PrintBackground (Options > Advanced) and AutoRecover (Options > Save) in Word"
      Write-Host $msg; $restored += $msg; $results.settings_restored = $restored
    }
  }
  # Again, for anything the check's own Word changed (a Word ended while
  # loading an add-in can add it to the disabled items).
  Restore-Settings
  $results.word_after = $wordAfter
  if ($wordBefore.error -or $wordAfter.error) {
    Write-Host "could not compare PDFMaker in Word before and after: $($wordBefore.error) $($wordAfter.error); check File > Options > Add-ins"
  } elseif ("$($wordAfter.pdfmaker)" -ne "$($wordBefore.pdfmaker)") {
    Write-Host "PDFMaker in Word is now '$($wordAfter.pdfmaker)', was '$($wordBefore.pdfmaker)': check File > Options > Add-ins"
  } else { Write-Host "PDFMaker in Word as before: $($wordBefore.pdfmaker)" }
  }
  Save-Results
}
"wrote $Out"
