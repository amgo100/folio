# Opens the DrawingML fixtures of issue #1142 in Word and PowerPoint
# through COM: docx/drawingml.docx, docx/decorations.docx and
# pptx/drawingml.pptx. For each it exports a PDF, which measure.py reads,
# records every shape as the application reads it (place, size, line ends,
# text frame, the children of groups), saves a copy and reads that again.
# For decorations.docx it then makes three edits that make Word paginate
# differently from the layout the decorations were sized for, and exports
# a PDF after each. Usage:
#   powershell -File tests/office/probe-drawing.ps1 -Out <directory>
# then, where Python and Poppler are (the directory can be copied):
#   python tests/office/measure.py <directory>
param([Parameter(Mandatory)][string]$Out)
$ErrorActionPreference = "Stop"
$here = Split-Path -Parent $MyInvocation.MyCommand.Path
New-Item -ItemType Directory -Force $Out | Out-Null
$Out = (Resolve-Path $Out).Path
$results = [ordered]@{ files = [ordered]@{} }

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

# --- Word -------------------------------------------------------------------

$word = New-Object -ComObject Word.Application
$word.Visible = $false
$word.DisplayAlerts = 0
$results.word = "$($word.Version) build $($word.Build)"
"Word $($results.word)"

function Open-Doc($path) {
  # FileName, ConfirmConversions, ReadOnly, AddToRecentFiles, PasswordDocument,
  # PasswordTemplate, Revert, WritePasswordDocument, WritePasswordTemplate,
  # Format, Encoding, Visible, OpenAndRepair, DocumentDirection, NoEncodingDialog
  $word.Documents.Open($path, $false, $true, $false, "", "", $false, "", "", 0, 0, $false, $false, 0, $true)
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
  $out = @()
  foreach ($sh in $doc.Shapes) { $out += Get-WordShape $sh }
  ,$out
}

# Each line of a decorated block (paragraphs that start with a tag such as
# D1L3), with its page and the top of its first line.
function Get-Lines($doc) {
  $out = @()
  foreach ($p in $doc.Paragraphs) {
    $t = $p.Range.Text.Trim()
    if ($t -match "^(PAGE\w+|\w+L\d+|CASE\w+|\w+A) ") {
      $r = $p.Range.Duplicate; $r.Collapse(1)
      $out += [ordered]@{ tag = $Matches[1]; page = $r.Information(3); y = $r.Information(6) }
    }
  }
  ,$out
}

function Export-Doc($doc, $name) {
  $doc.Repaginate()
  $doc.SaveAs2((Join-Path $Out "$name.pdf"), 17)  # wdFormatPDF
}

# Each file's work records its error and goes on, so that one failure
# leaves the rest measured and drawing.json written.
function Close-All() { foreach ($d in @($word.Documents)) { $d.Close(0) } }

try {
foreach ($name in "drawingml", "decorations") {
  $info = [ordered]@{}
  try {
    $doc = Open-Doc (Join-Path $here "docx\$name.docx")
    Export-Doc $doc "$name-docx"
    $info.pages = $doc.ComputeStatistics(2)
    $info.shapes = Get-Shapes $doc
    if ($name -eq "decorations") { $info.lines = Get-Lines $doc }
    $copy = Join-Path $Out "$name.roundtrip.docx"
    $doc.SaveAs2($copy, 16)  # wdFormatDocumentDefault
    $doc.Close(0)
    $doc = Open-Doc $copy
    $info.roundtrip_shapes = Get-Shapes $doc
    $doc.Close(0)
  } catch { $info.error = "$($_.Exception.Message)"; Close-All }
  $results.files["$name.docx"] = $info
}

# Word paginating differently from the layout the decorations were sized
# for: each edit on a fresh copy of decorations.docx, then a PDF.
$edits = [ordered]@{
  # Three lines before the D1 block, which move it down.
  "insert-before" = { param($doc)
    foreach ($p in $doc.Paragraphs) {
      if ($p.Range.Text -match "^CASED1 ") {
        # Each new paragraph lands directly before CASED1, below the last.
        foreach ($k in 1, 2, 3) { $p.Range.InsertParagraphBefore(); $p.Previous().Range.InsertBefore("INSERTED $k") }
        break
      }
    }
  }
  # The first line of the D1 block grows to three lines, the block taller than its decoration.
  "lengthen" = { param($doc)
    foreach ($p in $doc.Paragraphs) {
      if ($p.Range.Text -match "^D1L1 ") {
        $r = $p.Range.Duplicate; [void]$r.MoveEnd(1, -1); $r.Collapse(0)
        $r.InsertAfter(" followed by a sentence long enough to wrap this line of the block onto a second line and then onto a third line")
        break
      }
    }
  }
  # Two filler lines fewer before the S1 block, so that six of its lines
  # fit on the first page, where its decorations were sized for four.
  "delete-before" = { param($doc)
    foreach ($tag in "S1F1", "S1F2") {
      foreach ($p in $doc.Paragraphs) { if ($p.Range.Text -match "^$tag ") { $p.Range.Delete() | Out-Null; break } }
    }
  }
}
$results.edits = [ordered]@{}
foreach ($e in $edits.Keys) {
  try {
    $doc = Open-Doc (Join-Path $here "docx\decorations.docx")
    & $edits[$e] $doc
    Export-Doc $doc "decorations-$e"
    $results.edits[$e] = [ordered]@{ shapes = Get-Shapes $doc; lines = Get-Lines $doc }
    $doc.Close(0)
  } catch { $results.edits[$e] = [ordered]@{ error = "$($_.Exception.Message)" }; Close-All }
}
} finally {
  if ($word.Documents.Count -eq 0) { $word.Quit() }
}

# --- PowerPoint -------------------------------------------------------------

$pp = New-Object -ComObject PowerPoint.Application
$results.powerpoint = "$($pp.Build)"
"PowerPoint $($pp.Build)"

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

$path = Join-Path $here "pptx\drawingml.pptx"
$info = [ordered]@{}
try {
  # FileName, ReadOnly, Untitled, WithWindow
  $pres = $pp.Presentations.Open($path, -1, 0, 0)
  $pres.ExportAsFixedFormat((Join-Path $Out "drawingml-pptx.pdf"), 2)  # ppFixedFormatTypePDF
  $dir = Join-Path $Out "drawingml-pptx"
  New-Item -ItemType Directory -Force $dir | Out-Null
  foreach ($slide in $pres.Slides) { $slide.Export((Join-Path $dir "slide$($slide.SlideIndex).png"), "PNG", 1920, 1080) }
  $info.slides = Get-Deck $pres
  $copy = Join-Path $Out "drawingml.roundtrip.pptx"
  $pres.SaveCopyAs($copy)
  $pres.Close()
  $pres = $pp.Presentations.Open($copy, -1, 0, 0)
  $info.roundtrip_slides = Get-Deck $pres
  $pres.Close()
} catch {
  $info.error = "$($_.Exception.Message)"
  foreach ($p in @($pp.Presentations)) { $p.Close() }
} finally {
  if ($pp.Presentations.Count -eq 0) { $pp.Quit() }
}
$results.files["drawingml.pptx"] = $info

$results | ConvertTo-Json -Depth 10 | Set-Content -Encoding utf8 (Join-Path $Out "drawing.json")
"wrote $Out"
