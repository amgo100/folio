# The restyle check of M5's exit (SPEC §11.2, §15; issue #116): changing a
# main style in Word restyles every instance of it, and nothing else.
#
# For each DOCX, and each main paragraph style its text uses (a style in use
# that is not a numbered variant "Question 2" based on "Question", and the
# main style of each variant in use), the probe
# opens the document afresh, changes the style through COM as the Modify
# Style dialog of Word's style pane does (underline on, font colour
# #123456), and reads every paragraph of every story again: the body, table
# cells, text boxes, footnotes, headers and footers. Then
#
# - every paragraph in the style, or in a style based on it at any depth
#   (its variants, and the main styles of exported blocks inside it), must
#   be underlined throughout: Folio writes no underline in any style or run,
#   so nothing can override it (a paragraph holding a formula, whose math
#   runs Word formats apart, is listed under `notes` instead);
# - the paragraphs that take the colour throughout, or in part, are counted
#   (a run's own colour, from a content override, a character style or a
#   formula, and a variant's own colour, keep theirs);
# - every other paragraph must read as before.
#
# Usage, on Windows with Word (Microsoft 365):
#   powershell -File tests/office/probe-restyle.ps1 -In <packages> -Out <directory>
# writes <directory>\restyle.json and exits with 1 if any style fails.
# probe-outputs.ps1 runs the same check on every DOCX it opens, into
# outputs.json, unless it is given -SkipRestyle.
# The parameters have names of their own, so that probe-outputs.ps1 can
# dot-source this file for Test-Restyle without losing its -In and -Out.
param(
  [Alias("In")][string]$RestyleIn,
  [Alias("Out")][string]$RestyleOut
)

# Underline and colour of a range; Word gives 9999999 (wdUndefined) for a
# range whose characters differ.
$script:RestyleColour = 0x563412  # #123456 as Word's BGR

function Get-RestyleParagraphs($doc) {
  # Every paragraph of every story, in a fixed order: a story's ranges are
  # chained by NextStoryRange (each text box, each header).
  $out = New-Object System.Collections.ArrayList
  foreach ($story in $doc.StoryRanges) {
    $r = $story
    $part = 0
    while ($r -ne $null) {
      $n = 0
      foreach ($p in $r.Paragraphs) {
        $n += 1
        $text = $p.Range.Text
        if ($text.Length -gt 40) { $text = $text.Substring(0, 40) }
        [void]$out.Add([ordered]@{
          where = "story $($r.StoryType).$part, paragraph $n"
          style = "$($p.Style.NameLocal)"
          text = $text.Trim()
          underline = [int]$p.Range.Font.Underline
          colour = [int]$p.Range.Font.Color
          formulas = [int]$p.Range.OMaths.Count
        })
      }
      $r = $r.NextStoryRange
      $part += 1
    }
  }
  ,$out
}

function Get-BaseName($style) {
  $b = $style.BaseStyle
  if ($b -eq $null) { return "" }
  if ($b -is [string]) { return $b }
  return "$($b.NameLocal)"
}

# Opens `path` read-only, without a repair. $word is the application.
function Open-RestyleDoc($word, $path) {
  # FileName, ConfirmConversions, ReadOnly, AddToRecentFiles, PasswordDocument,
  # PasswordTemplate, Revert, WritePasswordDocument, WritePasswordTemplate,
  # Format, Encoding, Visible, OpenAndRepair, DocumentDirection, NoEncodingDialog
  $word.Documents.Open($path, $false, $true, $false, "", "", $false, "", "", 0, 0, $false, $false, 0, $true)
}

# The restyle check of one document. Returns its record, with `failures` a
# list of strings.
function Test-Restyle($word, $path) {
  $info = [ordered]@{ styles = [ordered]@{}; failures = @() }
  $doc = Open-RestyleDoc $word $path
  try {
  $before = Get-RestyleParagraphs $doc
  # Each style in use and the chain of styles it is based on.
  $chains = @{}
  foreach ($name in ($before | ForEach-Object { $_.style } | Sort-Object -Unique)) {
    $chain = @($name)
    $s = $name
    for ($i = 0; $i -lt 32; $i += 1) {
      $base = Get-BaseName $doc.Styles.Item($s)
      if ($base -eq "" -or $chain -contains $base) { break }
      $chain += $base
      $s = $base
    }
    $chains[$name] = $chain
  }
  $main = @()
  foreach ($name in $chains.Keys) {
    $variant = $name -match '^(.*) (\d+)$' -and $chains[$name].Count -gt 1 -and $chains[$name][1] -eq $Matches[1]
    if (-not $variant) { $main += $name }
    elseif ($main -notcontains $chains[$name][1]) { $main += $chains[$name][1] }
  }
  $main = @($main | Sort-Object -Unique)
  # A numbered name beside a style of the plain name is a variant, and a
  # variant must be based on its main style.
  foreach ($name in $main) {
    if ($name -match '^(.*) (\d+)$' -and $Matches[1] -ne "Heading") {
      $plain = $Matches[1]
      $exists = $true
      try { [void]$doc.Styles.Item($plain) } catch { $exists = $false }
      if ($exists) { $info.failures += "$name`: a variant not based on $plain" }
    }
  }
  } finally { $doc.Close(0) }
  foreach ($style in ($main | Sort-Object)) {
    $doc = Open-RestyleDoc $word $path
    try {
      $st = $doc.Styles.Item($style)
      $st.Font.Underline = 1  # wdUnderlineSingle
      $st.Font.Color = $script:RestyleColour
      $after = Get-RestyleParagraphs $doc
    } finally { $doc.Close(0) }
    $rec = [ordered]@{ own = 0; based_on_it = 0; coloured = 0; partly_coloured = 0; notes = @(); failures = @() }
    if ($after.Count -ne $before.Count) {
      $rec.failures += "the document has $($after.Count) paragraphs after the change, $($before.Count) before"
    } else {
      for ($i = 0; $i -lt $before.Count; $i += 1) {
        $b = $before[$i]; $a = $after[$i]
        $what = "$($b.where) ($($b.style)): '$($b.text)'"
        if ($b.style -eq $style -or $chains[$b.style] -contains $style) {
          if ($b.style -eq $style) { $rec.own += 1 } else { $rec.based_on_it += 1 }
          if ($a.colour -eq $script:RestyleColour) { $rec.coloured += 1 }
          elseif ($a.colour -eq 9999999) { $rec.partly_coloured += 1 }
          if ($a.underline -ne 1) {
            if ($b.formulas -gt 0) { $rec.notes += "formula paragraph not underlined throughout: $what" }
            elseif ($b.style -eq $style) { $rec.failures += "not underlined throughout: $what" }
            else { $rec.failures += "not underlined throughout, though its style is based on it: $what" }
          }
        } elseif ($a.underline -ne $b.underline -or $a.colour -ne $b.colour) {
          $rec.failures += "changed, though its style is not based on it: $what"
        }
      }
    }
    if ($rec.own + $rec.based_on_it -eq 0) { $rec.failures += "no paragraph found in the style or a style based on it" }
    $info.styles[$style] = $rec
    foreach ($f in $rec.failures) { $info.failures += "$style`: $f" }
  }
  $info
}

if ($RestyleIn) {
  if (-not $RestyleOut) { throw "give -Out with -In" }
  $ErrorActionPreference = "Stop"
  $In = (Resolve-Path $RestyleIn).Path
  New-Item -ItemType Directory -Force $RestyleOut | Out-Null
  $Out = (Resolve-Path $RestyleOut).Path
  $word = New-Object -ComObject Word.Application
  $word.Visible = $false
  $word.DisplayAlerts = 0
  $results = [ordered]@{ word = "$($word.Version) build $($word.Build)"; files = [ordered]@{}; failures = @() }
  foreach ($f in Get-ChildItem $In -Filter *.docx) {
    if ($f.Name -like "*.roundtrip.docx") { continue }
    try { $info = Test-Restyle $word $f.FullName } catch {
      $info = [ordered]@{ error = "$($_.Exception.Message)"; failures = @("the check stopped: $($_.Exception.Message)") }
    }
    $results.files[$f.Name] = $info
    foreach ($x in $info.failures) { $results.failures += [ordered]@{ file = $f.Name; why = $x } }
    if ($info.failures.Count -eq 0) { "ok   $($f.Name): $($info.styles.Keys -join ', ')" }
    else { "FAIL $($f.Name): $($info.failures.Count) failures" }
  }
  if ($word.Documents.Count -eq 0) { $word.Quit() }
  $results | ConvertTo-Json -Depth 8 | Set-Content -Encoding utf8 (Join-Path $Out "restyle.json")
  "wrote $Out"
  if ($results.failures.Count -gt 0) { exit 1 }
}
