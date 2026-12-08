# The restyle check of M5's exit (SPEC §11.2, §15; issue #116): changing a
# main style in Word restyles every instance of it, and nothing else.
#
# For each DOCX, the probe takes each main style its text uses: each
# paragraph or character style in use that is not a numbered variant
# ("Question 2" based on "Question"), and the main style of each variant in
# use. For each one, it opens the document afresh and changes the style
# through COM, as the Modify Style dialog of Word's style pane does
# (underline on, font colour #123456). Then it reads every paragraph of
# every story again (the body, table cells, text boxes, footnotes, headers
# and footers), and every run in each character style, which Word's Find
# gives:
#
# - Each paragraph in the paragraph style, or in a style based on it at
#   any depth (its variants, and the main styles of exported blocks inside
#   it, such as Part under Question), must be underlined throughout. Folio
#   writes no underline in any style or run, so nothing can override it. A
#   paragraph holding a formula is listed under `notes` instead, since Word
#   formats math runs apart.
# - Such a paragraph must also take the colour, unless a style between it
#   and the changed one sets a colour of its own (its colour differs from
#   its base style's), or the paragraph's colour differed from its style's
#   before the change (a run's own colour, from a content override, a
#   character style or a formula, which is counted as partly coloured).
# - The same holds for the runs of a character style and of the character
#   styles based on it.
# - Every other paragraph must read as before. A paragraph holding a run of
#   a changed character style is not compared as a whole.
# - A style named like a variant ("X 2") of a style that exists but not
#   based on it fails.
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

# Word gives 9999999 (wdUndefined) for a range whose characters differ.
$script:RestyleColour = 0x563412  # #123456 as Word's BGR
$script:Mixed = 9999999

# Every story range of the document, with a name: a story's ranges are
# chained by NextStoryRange (each text box, each header).
function Get-RestyleStories($doc) {
  $out = @()
  foreach ($story in $doc.StoryRanges) {
    $r = $story
    $part = 0
    while ($r -ne $null) {
      $out += ,@("$($r.StoryType).$part", $r)
      $r = $r.NextStoryRange
      $part += 1
    }
  }
  ,$out
}

function Get-RestyleText($range) {
  $text = "$($range.Text)"
  if ($text.Length -gt 40) { $text = $text.Substring(0, 40) }
  $text.Trim()
}

# Every paragraph of every story, in a fixed order.
function Get-RestyleParagraphs($doc) {
  $out = New-Object System.Collections.ArrayList
  foreach ($s in (Get-RestyleStories $doc)) {
    $n = 0
    foreach ($p in $s[1].Paragraphs) {
      $n += 1
      [void]$out.Add([ordered]@{
        where = "story $($s[0]), paragraph $n"
        key = "$($s[0])@$($p.Range.Start)"
        style = "$($p.Style.NameLocal)"
        text = Get-RestyleText $p.Range
        underline = [int]$p.Range.Font.Underline
        colour = [int]$p.Range.Font.Color
        formulas = [int]$p.Range.OMaths.Count
      })
    }
  }
  ,$out
}

# Every run in character style `name`, in a fixed order, with the key of
# its paragraph.
function Get-RestyleRuns($doc, $name) {
  $out = New-Object System.Collections.ArrayList
  foreach ($s in (Get-RestyleStories $doc)) {
    $r = $s[1].Duplicate
    $f = $r.Find
    $f.ClearFormatting()
    $f.Text = ""
    $f.Format = $true
    $f.Style = $name
    $f.Forward = $true
    $f.Wrap = 0  # wdFindStop
    $last = -1
    for ($i = 0; $i -lt 10000 -and $f.Execute(); $i += 1) {
      if ($r.Start -le $last -or $r.End -le $r.Start) { break }
      $last = $r.Start
      [void]$out.Add([ordered]@{
        where = "story $($s[0]), offset $($r.Start)"
        key = "$($s[0])@$($r.Paragraphs.Item(1).Range.Start)"
        style = $name
        text = Get-RestyleText $r
        underline = [int]$r.Font.Underline
        colour = [int]$r.Font.Color
        formulas = [int]$r.OMaths.Count
      })
      $r.Collapse(0)  # wdCollapseEnd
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

# Each of `names` and the chain of styles it is based on, itself first.
function Get-RestyleChains($doc, $names) {
  $chains = @{}
  foreach ($name in $names) {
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
  $chains
}

# The main styles among `chains`: those that are not variants, and the
# main style of each variant.
function Get-RestyleMain($chains) {
  $main = @()
  foreach ($name in $chains.Keys) {
    $variant = $name -match '^(.*) (\d+)$' -and $chains[$name].Count -gt 1 -and $chains[$name][1] -eq $Matches[1]
    if (-not $variant) { $main += $name }
    elseif ($main -notcontains $chains[$name][1]) { $main += $chains[$name][1] }
  }
  @($main | Sort-Object -Unique)
}

# Opens `path` read-only, without a repair. $word is the application.
function Open-RestyleDoc($word, $path) {
  # FileName, ConfirmConversions, ReadOnly, AddToRecentFiles, PasswordDocument,
  # PasswordTemplate, Revert, WritePasswordDocument, WritePasswordTemplate,
  # Format, Encoding, Visible, OpenAndRepair, DocumentDirection, NoEncodingDialog
  $word.Documents.Open($path, $false, $true, $false, "", "", $false, "", "", 0, 0, $false, $false, 0, $true)
}

# Compares one paragraph or run `b` (before) and `a` (after) of a style in
# the changed style's family. `between` is whether a style between them
# sets a colour of its own; `own` its style's colour before the change.
function Test-RestyleItem($rec, $b, $a, $isOwn, $between, $own) {
  $what = "$($b.where) ($($b.style)): '$($b.text)'"
  if ($isOwn) { $rec.own += 1 } else { $rec.based_on_it += 1 }
  if ($a.colour -eq $script:RestyleColour) { $rec.coloured += 1 }
  elseif ($a.colour -eq $script:Mixed) { $rec.partly_coloured += 1 }
  if ($b.formulas -gt 0) {
    if ($a.underline -ne 1) { $rec.notes += "formula not underlined throughout: $what" }
    return
  }
  if ($a.underline -ne 1) {
    if ($isOwn) { $rec.failures += "not underlined throughout: $what" }
    else { $rec.failures += "not underlined throughout, though its style is based on it: $what" }
  }
  if (-not $between -and $b.colour -eq $own -and $a.colour -ne $script:RestyleColour) {
    $rec.failures += "colour $($a.colour), not the style's, though no style between sets one: $what"
  }
}

# The restyle check of one document. Returns its record, with `failures` a
# list of strings.
function Test-Restyle($word, $path) {
  $info = [ordered]@{ styles = [ordered]@{}; characters = [ordered]@{}; failures = @() }
  $doc = Open-RestyleDoc $word $path
  try {
    $before = Get-RestyleParagraphs $doc
    $chains = Get-RestyleChains $doc ($before | ForEach-Object { $_.style } | Sort-Object -Unique)
    # Character styles with runs, Word's own default left out.
    $runs = @{}
    foreach ($st in $doc.Styles) {
      if ($st.Type -ne 2 -or $st.NameLocal -eq "Default Paragraph Font") { continue }  # wdStyleTypeCharacter
      $found = Get-RestyleRuns $doc $st.NameLocal
      if ($found.Count -gt 0) { $runs[$st.NameLocal] = $found }
    }
    $cchains = Get-RestyleChains $doc @($runs.Keys | Sort-Object)
    # Each style's colour, and whether it sets one of its own.
    $colour = @{}; $sets = @{}
    foreach ($c in @($chains.Values) + @($cchains.Values)) {
      foreach ($name in $c) {
        if (-not $colour.ContainsKey($name)) { $colour[$name] = [int]$doc.Styles.Item($name).Font.Color }
      }
    }
    foreach ($c in @($chains.Values) + @($cchains.Values)) {
      for ($i = 0; $i -lt $c.Count; $i += 1) {
        if ($i + 1 -lt $c.Count) { $sets[$c[$i]] = $colour[$c[$i]] -ne $colour[$c[$i + 1]] }
        elseif (-not $sets.ContainsKey($c[$i])) { $sets[$c[$i]] = $colour[$c[$i]] -ne -16777216 }  # wdColorAutomatic
      }
    }
    $main = Get-RestyleMain $chains
    $cmain = Get-RestyleMain $cchains
    # A numbered name beside a style of the plain name is a variant, and a
    # variant must be based on its main style.
    foreach ($name in @($main) + @($cmain)) {
      if ($name -match '^(.*) (\d+)$' -and $Matches[1] -ne "Heading") {
        $plain = $Matches[1]
        $exists = $true
        try { [void]$doc.Styles.Item($plain) } catch { $exists = $false }
        if ($exists) { $info.failures += "$name`: a variant not based on $plain" }
      }
    }
  } finally { $doc.Close(0) }

  # Whether a style strictly between `chain`'s first style and `style`
  # sets a colour of its own; the first style itself counts.
  function Test-Between($chain, $style) {
    foreach ($s in $chain) {
      if ($s -eq $style) { return $false }
      if ($sets[$s]) { return $true }
    }
    $false
  }

  foreach ($kind in "paragraph", "character") {
    $list = if ($kind -eq "paragraph") { $main } else { $cmain }
    foreach ($style in $list) {
      $doc = Open-RestyleDoc $word $path
      try {
        $st = $doc.Styles.Item($style)
        $st.Font.Underline = 1  # wdUnderlineSingle
        $st.Font.Color = $script:RestyleColour
        $after = Get-RestyleParagraphs $doc
        $arun = @{}
        if ($kind -eq "character") {
          foreach ($name in $runs.Keys) {
            if ($cchains[$name] -contains $style) { $arun[$name] = Get-RestyleRuns $doc $name }
          }
        }
      } finally { $doc.Close(0) }
      $rec = [ordered]@{ own = 0; based_on_it = 0; coloured = 0; partly_coloured = 0; notes = @(); failures = @() }
      # Paragraphs holding a run of the family of a changed character style.
      $holding = @{}
      if ($kind -eq "character") {
        foreach ($name in $arun.Keys) {
          $b = $runs[$name]; $a = $arun[$name]
          if ($a.Count -ne $b.Count) {
            $rec.failures += "$($a.Count) runs in $name after the change, $($b.Count) before"
            continue
          }
          for ($i = 0; $i -lt $b.Count; $i += 1) {
            $holding[$b[$i].key] = $true
            Test-RestyleItem $rec $b[$i] $a[$i] ($name -eq $style) (Test-Between $cchains[$name] $style) $colour[$name]
          }
        }
      }
      if ($after.Count -ne $before.Count) {
        $rec.failures += "the document has $($after.Count) paragraphs after the change, $($before.Count) before"
      } else {
        for ($i = 0; $i -lt $before.Count; $i += 1) {
          $b = $before[$i]; $a = $after[$i]
          if ($kind -eq "paragraph" -and $chains[$b.style] -contains $style) {
            Test-RestyleItem $rec $b $a ($b.style -eq $style) (Test-Between $chains[$b.style] $style) $colour[$b.style]
          } elseif ($holding.ContainsKey($b.key)) {
            continue
          } elseif ($a.underline -ne $b.underline -or $a.colour -ne $b.colour) {
            $rec.failures += "changed, though its style is not based on it: $($b.where) ($($b.style)): '$($b.text)'"
          }
        }
      }
      if ($rec.own + $rec.based_on_it -eq 0) { $rec.failures += "nothing found in the style or a style based on it" }
      if ($kind -eq "paragraph") { $info.styles[$style] = $rec } else { $info.characters[$style] = $rec }
      foreach ($f in $rec.failures) { $info.failures += "$style`: $f" }
    }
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
    if ($info.failures.Count -eq 0) { "ok   $($f.Name): $((@($info.styles.Keys) + @($info.characters.Keys)) -join ', ')" }
    else { "FAIL $($f.Name): $($info.failures.Count) failures" }
  }
  if ($word.Documents.Count -eq 0) { $word.Quit() }
  $results | ConvertTo-Json -Depth 8 | Set-Content -Encoding utf8 (Join-Path $Out "restyle.json")
  "wrote $Out"
  if ($results.failures.Count -gt 0) { exit 1 }
}
