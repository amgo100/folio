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
  param($common, $path, $dest, $key, $edit, $progress, $method, $readWrite, $blankText)
  $ErrorActionPreference = "Stop"
  . ([scriptblock]::Create($common))
  function Open-Doc($word, $p) {
    # FileName, ConfirmConversions, ReadOnly, AddToRecentFiles, PasswordDocument,
    # PasswordTemplate, Revert, WritePasswordDocument, WritePasswordTemplate,
    # Format, Encoding, Visible, OpenAndRepair, DocumentDirection, NoEncodingDialog
    $word.Documents.Open($p, $false, $true, $false, "", "", $false, "", "", 0, 0, $false, $false, 0, $true)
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
      $source = Join-Path $dest "$key.source.docx"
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
    $pdf = Join-Path $dest "$key.pdf"
    # The ways of exporting (#1142). On the maintainer's
    # machine Word's COM-driven PDF export hangs with Acrobat's PDFMaker
    # add-in loaded, while Save As PDF by hand works.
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
      "xps" { $doc.ExportAsFixedFormat((Join-Path $dest "$key.xps"), 18) }  # wdExportFormatXPS
      "print" {
        # Printed to a file by Windows' own PDF printer. Word's ActivePrinter
        # is Windows' default printer, which the probe puts back afterwards.
        $word.ActivePrinter = "Microsoft Print to PDF"
        # Background, Append, Range (all), OutputFileName, From, To, Item
        # (content), Copies, Pages, PageType (all), PrintToFile.
        $doc.PrintOut($false, $false, 0, $pdf, "", "", 0, 1, "", 0, $true)
        # The spooler writes the file after PrintOut returns: wait until it
        # is there and its size has stopped changing for a second.
        $last = -1; $steady = 0
        for ($i = 0; $i -lt 60 -and $steady -lt 2; $i++) {
          Start-Sleep -Milliseconds 500
          $size = if (Test-Path $pdf) { (Get-Item $pdf).Length } else { -1 }
          if ($size -gt 0 -and $size -eq $last) { $steady++ } else { $steady = 0 }
          $last = $size
        }
      }
      default { throw "unknown way of exporting: $method" }
    }
    $info.export_seconds = [math]::Round($clock.Elapsed.TotalSeconds, 1)
    if ($key -like "selftest*") { throw "selftest-done" }
    Step "read shapes"
    $info.pages = $doc.ComputeStatistics(2)
    $info.shapes = Get-Shapes $doc
    if ($key -like "decorations*") { $info.lines = Get-Lines $doc }
    if (-not $edit) {
      Step "save copy"
      $copy = Join-Path $dest "$key.roundtrip.docx"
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
    try { $doc.Close(0) } catch {}
    try { $word.Quit(0) } catch {}
  }
  Step "done"
  $info | ConvertTo-Json -Depth 10 | Set-Content -Encoding utf8 (Join-Path $dest "$key.json")
}

# The deck: export a PDF and PNGs, read every shape, save a copy and read it.
$pptJob = {
  param($common, $path, $dest, $key, $edit, $progress, $method, $readWrite, $blankText)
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
    try { $pres.SaveAs((Join-Path $dest "$key.pdf"), 32) }  # ppSaveAsPDF
    catch { $info.pdf_error = "$($_.Exception.Message)" }
    $info.export_seconds = [math]::Round($clock.Elapsed.TotalSeconds, 1)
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
  $progress = Join-Path $Out "$key.progress.txt"
  $json = Join-Path $Out "$key.json"
  $pdf = Join-Path $Out "$key.pdf"
  # Nothing of an earlier run into the same directory may pass for this one.
  Remove-Item -ErrorAction SilentlyContinue $progress, $json, $pdf, (Join-Path $Out "$key.xps"),
    (Join-Path $Out "$key.roundtrip.*"), (Join-Path $Out "$key.source.docx")
  $job = Start-Job -ScriptBlock $block -ArgumentList $common, $path, $Out, $key, $edit, $progress,
    $method, $readWrite, $blankText
  $finished = Wait-Job $job -Timeout $limit
  $step = try { (Get-Content $progress -Raw -ErrorAction Stop).Trim() } catch { "not started" }
  if ($null -eq $finished) {
    # Word first: Stop-Job waits for the blocked COM call to return, which
    # it does only once Word is gone (the third run took 3 minutes a timeout).
    Stop-Office
    Stop-Job $job
    $entry = [ordered]@{ timeout = $limit; step = $step; method = $method; read_write = $readWrite }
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
  Start-Sleep -Seconds 2
  Stop-Office
  # A PDF that a killed or failed export may have left half written.
  if ($method -eq "print") {
    # A print job left in the queue could write the file after it is removed.
    Get-PrintJob -PrinterName "Microsoft Print to PDF" -ErrorAction SilentlyContinue |
      Remove-PrintJob -ErrorAction SilentlyContinue
  }
  $xps = Join-Path $Out "$key.xps"
  # A file the export did not finish: a later step's failure keeps it.
  if ($null -eq $entry.export_seconds) { Remove-Item -ErrorAction SilentlyContinue $pdf, $xps }
  # A way of exporting works only if it wrote a file (a PDF, or XPS).
  $wrote = ((Test-Path $pdf) -and ((Get-Item $pdf).Length -gt 0)) -or
           ((Test-Path $xps) -and ((Get-Item $xps).Length -gt 0))
  if ($null -ne $entry.export_seconds) { Write-Host "  exported in $($entry.export_seconds) s$(if (-not $wrote) { ', but wrote no file' })" }
  # The entry is a dictionary (a timeout, a failed job) or the job's JSON.
  if ($entry -is [Collections.IDictionary]) { $entry["wrote_file"] = $wrote }
  else { $entry | Add-Member -Force -NotePropertyName wrote_file -NotePropertyValue $wrote }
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
# LoadBehavior (Word may store a disconnect there) and Windows' default
# printer (Word's ActivePrinter is it).
# Nothing an earlier run into the same directory left may pass for this run's.
foreach ($pattern in "selftest-*", "drawingml-*", "decorations-*") {
  Remove-Item -Recurse -Force -ErrorAction SilentlyContinue (Join-Path $Out $pattern)
}
Remove-Item -ErrorAction SilentlyContinue $resultsPath

$watched = @(
  @("HKCU:\Software\Microsoft\Office\Word\Addins\PDFMaker.OfficeAddin", "LoadBehavior"),
  @("HKCU:\Software\Microsoft\Office\16.0\Word\Addins\PDFMaker.OfficeAddin", "LoadBehavior"),
  @("HKLM:\Software\Microsoft\Office\Word\Addins\PDFMaker.OfficeAddin", "LoadBehavior"),
  @("HKLM:\Software\WOW6432Node\Microsoft\Office\Word\Addins\PDFMaker.OfficeAddin", "LoadBehavior"),
  # Set when a default printer is chosen; it turns off "Let Windows manage
  # my default printer".
  @("HKCU:\Software\Microsoft\Windows NT\CurrentVersion\Windows", "LegacyDefaultPrinterMode"))
# Where Word lists add-ins it turned off after a crash, which a Word ended
# mid-load could add to.
$disabledKey = "HKCU:\Software\Microsoft\Office\16.0\Word\Resiliency\DisabledItems"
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
function Get-DisabledItems {
  # A list even of none or one, which PowerShell would otherwise unroll.
  if (Test-Path $disabledKey) { ,@((Get-Item $disabledKey).GetValueNames()) } else { ,@() }
}
function Get-DefaultPrinter {
  try { (Get-CimInstance Win32_Printer -Filter "Default=TRUE" -ErrorAction Stop).Name } catch { $null }
}
# PDFMaker's connection as a fresh Word reports it: wherever Office keeps
# the state, this is what the user's next Word will do.
function Get-PdfMakerConnected {
  $job = Start-Job -ScriptBlock {
    $word = New-Object -ComObject Word.Application
    try {
      @(foreach ($a in $word.COMAddIns) { if ($a.ProgID -like "PDFMaker*") { "$($a.ProgID): $($a.Connect)" } }) -join "; "
    } finally { $word.Quit(0) }
  }
  $done = Wait-Job $job -Timeout 60
  $state = if ($done) { try { "$(Receive-Job $job)" } catch { "could not read: $_" } } else { "could not read: Word did not answer in 60 s" }
  # Word first, as in Invoke-File: removing a job blocked in a COM call
  # waits until Word is gone.
  Stop-Office
  Remove-Job $job -Force
  if ($state -eq "") { "no PDFMaker add-in" } else { $state }
}
$regBefore = Get-RegState
$disabledBefore = Get-DisabledItems
$printerBefore = Get-DefaultPrinter
$pdfmakerBefore = Get-PdfMakerConnected
$results.settings_before = [ordered]@{
  registry = $regBefore; word_disabled_items = $disabledBefore
  default_printer = $printerBefore; pdfmaker_in_word = $pdfmakerBefore
}
Save-Results
Write-Host "settings before: $(($regBefore.GetEnumerator() | ForEach-Object { "$($_.Key) = $($_.Value)" }) -join '; ')"
Write-Host "  Word's disabled items: $($disabledBefore.Count); default printer: $printerBefore; PDFMaker in Word: $pdfmakerBefore"
$restored = @()
function Restore-Settings {
  try { Restore-SettingsNow } catch {
    $msg = "COULD NOT RESTORE: $($_.Exception.Message); compare with settings_before in drawing.json"
    Write-Host $msg; $script:restored += $msg; $results.settings_restored = $script:restored
  }
}
function Restore-SettingsNow {
  # The default printer first: choosing one turns LegacyDefaultPrinterMode
  # on, which the registry values below then put back.
  $printer = Get-DefaultPrinter
  if ($printer -ne $printerBefore) {
    if ($printerBefore) {
      (New-Object -ComObject WScript.Network).SetDefaultPrinter($printerBefore)
      $msg = "restored the default printer from $printer to $printerBefore"
    } else {
      $msg = "CHANGED and not restored: the default printer is now $printer (there was none known before)"
    }
    Write-Host $msg; $script:restored += $msg
  }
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
  foreach ($name in (Get-DisabledItems)) {
    if ($disabledBefore -notcontains $name) {
      Remove-ItemProperty $disabledKey -Name $name -Force
      $msg = "removed $name, which Word added to its disabled items during the run"
      Write-Host $msg; $script:restored += $msg
    }
  }
  $results.settings_restored = $script:restored
}

try {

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
# Without side effects first: the add-in's state, the default printer and
# a format measure.py cannot read come last.
$wayList = @("export-visible", "export-full", "export", "saveas", "export-nopdfmaker", "print", "xps")
if (-not $printerBefore) {
  # Printing sets Windows' default printer, which could not be put back.
  $wayList = @($wayList | Where-Object { $_ -ne "print" })
  "  (not printing: Windows' default printer is not known, so it could not be put back)"
}
foreach ($way in $wayList) {
  $e = Invoke-File "selftest-blank-$way" $wordJob "" -method $way -blankText $true -limit $SelfTestTimeout
  Restore-Settings
  $ways[$way] = [bool]($e.wrote_file -and -not ($e.timeout -or $e.error))
}
[void](Invoke-File "selftest-pptx" $pptJob (Join-Path $selftestDir "selftest.pptx") -limit $SelfTestTimeout)

$chosen = $null
foreach ($way in $ways.Keys) {
  if (-not $ways[$way]) { continue }
  $e = Invoke-File "selftest-minimal-$way" $wordJob $minimal -method $way -limit $SelfTestTimeout
  Restore-Settings
  if ($e.wrote_file -and -not ($e.timeout -or $e.error)) { $chosen = @{ method = $way; rw = $false }; break }
}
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
    Restore-Settings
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
    Restore-Settings
  }
}

[void](Invoke-File "drawingml-pptx" $pptJob (Join-Path $here "pptx\drawingml.pptx"))

} finally {
  # Every Word and PowerPoint the probe started, whatever stopped it, and
  # the settings a way of exporting may have changed.
  Stop-Office
  Restore-Settings
  $pdfmakerAfter = Get-PdfMakerConnected
  # Again, for anything the check's own Word changed (a Word ended while
  # loading an add-in can add it to the disabled items).
  Restore-Settings
  $results.pdfmaker_in_word_after = $pdfmakerAfter
  if ($pdfmakerAfter -ne $pdfmakerBefore) {
    Write-Host "PDFMaker in Word is now '$pdfmakerAfter', was '$pdfmakerBefore': check File > Options > Add-ins"
  } else { Write-Host "PDFMaker in Word as before: $pdfmakerBefore" }
  Save-Results
}
"wrote $Out"
