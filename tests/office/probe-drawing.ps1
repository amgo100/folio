# Opens the DrawingML fixtures of issue #1142 in Word and PowerPoint
# through COM: docx/drawingml-<panel>.docx, docx/decorations-<case>.docx
# and pptx/drawingml.pptx. For each it exports a PDF, which measure.py reads,
# records every shape as the application reads it (place, size, line ends,
# text frame, the children of groups), saves a copy and reads that again.
# Then it makes three edits to decorations files that make Word paginate
# differently from the layout the decorations were sized for, and exports a
# PDF after each. Usage:
#   powershell -File tests/office/probe-drawing.ps1 -Out <directory> [-Timeout 120]
# then, where Python and Poppler are (the directory can be copied):
#   python tests/office/measure.py <directory>
#
# Each file runs in a job of its own, with a Word or PowerPoint of its own,
# for at most -Timeout seconds. A file that takes longer is recorded as a
# timeout with the step it was on, the Word or PowerPoint the job started is
# ended, and the next file runs. drawing.json is written again after every
# file, so whatever stops the probe leaves the files before it recorded.
param([Parameter(Mandatory)][string]$Out, [int]$Timeout = 120)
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
  param($common, $path, $out, $key, $edit, $progress)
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
    Step "open"
    $doc = Open-Doc $word $path
    if ($edit) {
      Step "edit"; & ([scriptblock]::Create($edit)) $doc
      # Paginated again, so that the pages read below are the PDF's.
      Step "repaginate"; $doc.Repaginate()
    }
    Step "export PDF"
    $doc.ExportAsFixedFormat((Join-Path $out "$key.pdf"), 17)  # wdExportFormatPDF
    Step "read shapes"
    $info.pages = $doc.ComputeStatistics(2)
    $info.shapes = Get-Shapes $doc
    if ($key -like "decorations*") { $info.lines = Get-Lines $doc }
    if (-not $edit) {
      Step "save copy"
      $copy = Join-Path $out "$key.roundtrip.docx"
      $doc.SaveAs2($copy, 16)  # wdFormatDocumentDefault
      $doc.Close(0)
      Step "reopen copy"
      $doc = Open-Doc $word $copy
      $info.roundtrip_shapes = Get-Shapes $doc
    }
    $doc.Close(0)
  } catch {
    $info.error = "$($_.Exception.Message)"
  } finally {
    try { $word.Quit(0) } catch {}
  }
  Step "done"
  $info | ConvertTo-Json -Depth 10 | Set-Content -Encoding utf8 (Join-Path $out "$key.json")
}

# The deck: export a PDF and PNGs, read every shape, save a copy and read it.
$pptJob = {
  param($common, $path, $out, $key, $edit, $progress)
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
    Step "export PDF"
    $pres.ExportAsFixedFormat((Join-Path $out "$key.pdf"), 2)  # ppFixedFormatTypePDF
    Step "export PNG"
    $dir = Join-Path $out $key
    New-Item -ItemType Directory -Force $dir | Out-Null
    foreach ($slide in $pres.Slides) { $slide.Export((Join-Path $dir "slide$($slide.SlideIndex).png"), "PNG", 1920, 1080) }
    Step "read shapes"
    $info.slides = Get-Deck $pres
    Step "save copy"
    $copy = Join-Path $out "$key.roundtrip.pptx"
    $pres.SaveCopyAs($copy)
    $pres.Close()
    Step "reopen copy"
    $pres = $pp.Presentations.Open($copy, -1, 0, 0)
    $info.roundtrip_slides = Get-Deck $pres
    $pres.Close()
  } catch {
    $info.error = "$($_.Exception.Message)"
  } finally {
    try { $pp.Quit() } catch {}
  }
  Step "done"
  $info | ConvertTo-Json -Depth 10 | Set-Content -Encoding utf8 (Join-Path $out "$key.json")
}

# Runs one file's job for at most $Timeout seconds and records the result.
function Invoke-File($key, $block, $process, $path, $edit = "") {
  "$key ..."
  $progress = Join-Path $Out "$key.progress.txt"
  $json = Join-Path $Out "$key.json"
  $pdf = Join-Path $Out "$key.pdf"
  # Nothing of an earlier run into the same directory may pass for this one.
  Remove-Item -ErrorAction SilentlyContinue $progress, $json, $pdf, (Join-Path $Out "$key.roundtrip.*")
  $before = @(Get-Process $process -ErrorAction SilentlyContinue | ForEach-Object { $_.Id })
  $job = Start-Job -ScriptBlock $block -ArgumentList $common, $path, $Out, $key, $edit, $progress
  $finished = Wait-Job $job -Timeout $Timeout
  $step = try { (Get-Content $progress -Raw -ErrorAction Stop).Trim() } catch { "not started" }
  if ($null -eq $finished) {
    Stop-Job $job
    # End only the Word or PowerPoint this job started.
    Get-Process $process -ErrorAction SilentlyContinue |
      Where-Object { $before -notcontains $_.Id } | Stop-Process -Force -ErrorAction SilentlyContinue
    $entry = [ordered]@{ timeout = $Timeout; step = $step }
    "  timeout after $Timeout s, at: $step"
  } elseif (Test-Path $json) {
    $entry = Get-Content $json -Raw | ConvertFrom-Json
    if ($entry.error) { "  error: $($entry.error)" }
  } else {
    $why = try { Receive-Job $job 2>&1 | Out-String } catch { "$_" }
    $entry = [ordered]@{ error = "the job wrote no results: $why".Trim(); step = $step }
    "  $($entry.error)"
  }
  Remove-Job $job -Force
  # A PDF that a killed or failed export may have left half written.
  if ($entry.timeout -or $entry.error) { Remove-Item -ErrorAction SilentlyContinue $pdf }
  $results.files[$key] = $entry
  Save-Results
}

$docx = Join-Path $here "docx"
foreach ($f in @(Get-ChildItem $docx -Filter "drawingml-*.docx") + @(Get-ChildItem $docx -Filter "decorations-*.docx")) {
  Invoke-File $f.BaseName $wordJob "WINWORD" $f.FullName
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
foreach ($key in $edits.Keys) {
  $file, $edit = $edits[$key]
  Invoke-File $key $wordJob "WINWORD" (Join-Path $docx "$file.docx") $edit
}

Invoke-File "drawingml-pptx" $pptJob "POWERPNT" (Join-Path $here "pptx\drawingml.pptx")
"wrote $Out"
