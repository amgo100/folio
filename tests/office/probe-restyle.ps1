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
#   and the changed one sets a colour of its own, or the paragraph's colour
#   differed from its style's before the change (a run's own colour, from a
#   content override, a character style or a formula, which is counted as
#   partly coloured). A paragraph holding a run whose character style, or
#   one that is based on short of the changed one, sets a colour may be of
#   two colours, as the run rightly keeps its own (a run-in heading's
#   separator, in a paragraph in Normal); so with an underline. Which
#   styles set a colour or an underline is read
#   from the package's styles.xml.
# - Each style based on the changed one, as Word resolves it, must take
#   each new value unless it or a style between them sets that property.
# - The same holds for the runs of a character style and of the character
#   styles based on it.
# - A character style based on one that is linked to a paragraph style
#   (`w:link`) follows that paragraph style: its runs are checked when the
#   paragraph style changes, as those of a style based on it. A run-in
#   heading's separator is in such a style (D-1738-1).
# - Every other paragraph must read as before. A paragraph holding a run
#   that follows the changed style is not compared as a whole.
# - Word gives a run-in heading and the text after its style separator as
#   one paragraph, in the heading's style. It is read as its parts, each a
#   paragraph of the file, and each part is checked against its own style.
#   Text after the separator that keeps the colour the heading had, by
#   formatting of its own, fails (#1738).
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

# The parts of paragraph `$p`, as ranges in order: the paragraph itself,
# unless it holds style separators, the hidden paragraph marks that end
# run-in headings. Word counts what such marks join as one paragraph, but
# gives a position inside it the paragraph of its own part to a range that
# reads hidden text, so the parts are found from the last one back. The
# ranges keep that setting, which `Paragraphs` needs to name a part's style.
function Get-RestyleParts($p) {
  $whole = $p.Range
  if (-not $p.IsStyleSeparator) { return ,@($whole) }
  $parts = @()
  $end = $whole.End
  while ($end -gt $whole.Start) {
    $part = $whole.Duplicate
    $part.TextRetrievalMode.IncludeHiddenText = $true
    $part.SetRange($end - 1, $end)
    $start = [Math]::Max([int]$part.Paragraphs.Item(1).Range.Start, [int]$whole.Start)
    if ($start -ge $end) { throw "no start found for the part that ends at $end" }
    $part.SetRange($start, $end)
    $parts = @($part) + $parts
    $end = $start
  }
  ,$parts
}

# Every paragraph of every story, in a fixed order, one with style
# separators as its parts. Where Word shows hidden text or all marks, a
# setting of the user's that the check leaves alone, it counts the parts as
# paragraphs, so they are numbered here as it joins them otherwise: the
# result does not depend on the setting. `start` is the colour of the first
# character of a part after a separator, and null elsewhere.
function Get-RestyleParagraphs($doc) {
  $out = New-Object System.Collections.ArrayList
  foreach ($s in (Get-RestyleStories $doc)) {
    $n = 0
    $part = 0  # the parts read of a paragraph that goes on, else 0
    foreach ($p in $s[1].Paragraphs) {
      if ($part -eq 0) { $n += 1 }
      $parts = Get-RestyleParts $p
      # One part that ends with a separator: the next paragraph goes on.
      $open = $parts.Count -eq 1 -and $p.IsStyleSeparator
      for ($i = 0; $i -lt $parts.Count; $i += 1) {
        $r = $parts[$i]
        $where = "story $($s[0]), paragraph $n"
        $style = if ($parts.Count -gt 1) { $r.Paragraphs.Item(1).Style } else { $p.Style }
        $first = $null
        if ($parts.Count -gt 1 -or $open -or $part -gt 0) {
          $part += 1
          $where += ", part $part"
          if ($part -gt 1) {
            $c = $r.Duplicate
            $c.SetRange($r.Start, $r.Start + 1)
            $first = [int]$c.Font.Color
          }
        }
        [void]$out.Add([ordered]@{
          where = $where
          key = "$($s[0])@$($r.Start)"
          style = "$($style.NameLocal)"
          text = Get-RestyleText $r
          underline = [int]$r.Font.Underline
          colour = [int]$r.Font.Color
          formulas = [int]$r.OMaths.Count
          start = $first
        })
      }
      if (-not $open) { $part = 0 }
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
    # So that a run ends at a style separator, and its paragraph is the
    # part Get-RestyleParts gives.
    $r.TextRetrievalMode.IncludeHiddenText = $true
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
      $keys = @()
      foreach ($p in $r.Paragraphs) { $keys += "$($s[0])@$($p.Range.Start)" }
      [void]$out.Add([ordered]@{
        where = "story $($s[0]), offset $($r.Start)"
        keys = $keys
        pstyle = "$($r.Paragraphs.Item(1).Style.NameLocal)"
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

# What each style of the package's styles.xml sets itself, by name (keys
# compare without regard to case, as Word compares style names): whether
# its run properties hold a colour and an underline, and the name of the
# paragraph style a character style is linked to. Word's object model gives
# only resolved values, so this is read from the file.
function Get-RestyleXml($path) {
  $out = @{}
  try {
    Add-Type -AssemblyName System.IO.Compression.FileSystem
    $zip = [System.IO.Compression.ZipFile]::OpenRead($path)
    try {
      $entry = $zip.GetEntry("word/styles.xml")
      if ($entry -eq $null) { return $out }
      $reader = New-Object System.IO.StreamReader($entry.Open())
      try { $x = [xml]$reader.ReadToEnd() } finally { $reader.Close() }
    } finally { $zip.Dispose() }
  } catch { return $out }
  $ns = New-Object System.Xml.XmlNamespaceManager($x.NameTable)
  $ns.AddNamespace("w", "http://schemas.openxmlformats.org/wordprocessingml/2006/main")
  $names = @{}
  foreach ($st in $x.SelectNodes("//w:style[@w:type='paragraph']", $ns)) {
    $n = $st.SelectSingleNode("w:name/@w:val", $ns)
    if ($n -ne $null) { $names[$st.SelectSingleNode("@w:styleId", $ns).Value] = $n.Value }
  }
  foreach ($st in $x.SelectNodes("//w:style", $ns)) {
    $n = $st.SelectSingleNode("w:name/@w:val", $ns)
    if ($n -eq $null) { continue }
    $link = $null
    if ($st.SelectSingleNode("self::w:style[@w:type='character']/w:link", $ns) -ne $null) {
      $link = $names[$st.SelectSingleNode("w:link/@w:val", $ns).Value]
    }
    $out[$n.Value] = @{
      Color = $st.SelectSingleNode("w:rPr/w:color", $ns) -ne $null
      Underline = $st.SelectSingleNode("w:rPr/w:u", $ns) -ne $null
      Link = $link
    }
  }
  $out
}

function Get-BaseName($style) {
  $b = $style.BaseStyle
  if ($b -eq $null) { return "" }
  if ($b -is [string]) { return $b }
  return "$($b.NameLocal)"
}

# Each of `names` and the chain of styles it is based on, itself first. A
# character style that `links` (Get-RestyleXml's answer) links to a
# paragraph style stands in a chain as that paragraph style, since Word
# keeps the two the same.
function Get-RestyleChains($doc, $names, $links = @{}) {
  $chains = @{}
  foreach ($name in $names) {
    $chain = @($name)
    $s = $name
    for ($i = 0; $i -lt 32; $i += 1) {
      $base = Get-BaseName $doc.Styles.Item($s)
      if ($base -ne "" -and $links.ContainsKey($base) -and $links[$base].Link) {
        $base = "$($doc.Styles.Item($links[$base].Link).NameLocal)"
      }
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
  # The cast unwraps the string: Word can hang on a path PowerShell wrapped.
  $word.Documents.Open([string]$path, $false, $true, $false, "", "", $false, "", "", 0, 0, $false, $false, 0, $true)
}

# Compares one paragraph or run `b` (before) and `a` (after) of a style in
# the changed style's family. `between` is whether a style between them
# sets a colour of its own, `ubetween` an underline; `own` the colour its
# styles gave it before the change, which it had unless a run of it has a
# colour of its own. `ckept` is whether it holds a run that keeps a colour
# its character style sets, `ukept` an underline: it may then be mixed.
function Test-RestyleItem($rec, $b, $a, $isOwn, $between, $ubetween, $own, $ckept = $false, $ukept = $false) {
  $what = "$($b.where) ($($b.style)): '$($b.text)'"
  if ($isOwn) { $rec.own += 1 } else { $rec.based_on_it += 1 }
  if ($a.colour -eq $script:RestyleColour) { $rec.coloured += 1 }
  elseif ($a.colour -eq $script:Mixed) { $rec.partly_coloured += 1 }
  if ($b.formulas -gt 0) {
    if ($a.underline -ne 1) { $rec.notes += "formula not underlined throughout: $what" }
    return
  }
  if ($a.underline -ne 1 -and -not $ubetween -and -not ($ukept -and $a.underline -eq $script:Mixed)) {
    if ($isOwn) { $rec.failures += "not underlined throughout: $what" }
    else { $rec.failures += "not underlined throughout, though its style is based on it: $what" }
  }
  if (-not $between -and $b.colour -eq $own -and $a.colour -ne $script:RestyleColour -and -not ($ckept -and $a.colour -eq $script:Mixed)) {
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
    $dpf = "Default Paragraph Font"
    try { $dpf = "$($doc.Styles.Item(-66).NameLocal)" } catch { }  # wdStyleDefaultParagraphFont
    foreach ($st in $doc.Styles) {
      if ($st.Type -ne 2 -or $st.NameLocal -eq $dpf) { continue }  # wdStyleTypeCharacter
      $found = Get-RestyleRuns $doc $st.NameLocal
      if ($found.Count -gt 0) { $runs[$st.NameLocal] = $found }
    }
    $xml = Get-RestyleXml $path
    $cchains = Get-RestyleChains $doc @($runs.Keys | Sort-Object) $xml
    # Each style's resolved colour and underline, and whether it sets a
    # colour or an underline itself: from styles.xml, or, for a style whose
    # name Word gives in another language, from whether its colour
    # differs from its base style's.
    $colour = @{}; $uline = @{}; $sets = @{}; $usets = @{}
    foreach ($c in @($chains.Values) + @($cchains.Values)) {
      foreach ($name in $c) {
        if (-not $colour.ContainsKey($name)) {
          $font = $doc.Styles.Item($name).Font
          $colour[$name] = [int]$font.Color
          $uline[$name] = [int]$font.Underline
        }
      }
    }
    foreach ($c in @($chains.Values) + @($cchains.Values)) {
      for ($i = 0; $i -lt $c.Count; $i += 1) {
        $name = $c[$i]
        if ($xml.ContainsKey($name)) { $sets[$name] = $xml[$name].Color; $usets[$name] = $xml[$name].Underline }
        elseif ($i + 1 -lt $c.Count) { $sets[$name] = $colour[$name] -ne $colour[$c[$i + 1]]; $usets[$name] = $uline[$name] -ne $uline[$c[$i + 1]] }
        elseif (-not $sets.ContainsKey($name)) { $sets[$name] = $colour[$name] -ne -16777216; $usets[$name] = $uline[$name] -ne 0 }  # wdColorAutomatic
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

  # Whether a style between `chain`'s first style and `style` sets the
  # property `table` records; the first style counts, `style` does not.
  function Test-Between($chain, $style, $table) {
    foreach ($s in $chain) {
      if ($s -eq $style) { return $false }
      if ($table[$s]) { return $true }
    }
    $false
  }

  # The colour a run's styles give it: its character style's, where one
  # in its chain sets a colour, else its paragraph style's.
  function Get-RunColour($run) {
    foreach ($s in $cchains[$run.style]) { if ($sets[$s]) { return $colour[$run.style] } }
    if ($colour.ContainsKey($run.pstyle)) { return $colour[$run.pstyle] }
    $script:Mixed
  }

  # Paragraphs holding a run in any character style.
  $styled = @{}
  foreach ($found in $runs.Values) { foreach ($run in $found) { foreach ($k in $run.keys) { $styled[$k] = $true } } }

  foreach ($kind in "paragraph", "character") {
    $list = if ($kind -eq "paragraph") { $main } else { $cmain }
    foreach ($style in $list) {
      $doc = Open-RestyleDoc $word $path
      try {
        $st = $doc.Styles.Item($style)
        $st.Font.Underline = 1  # wdUnderlineSingle
        $st.Font.Color = $script:RestyleColour
        $after = Get-RestyleParagraphs $doc
        # The resolved font of each style in use whose chain holds it.
        # A character style may follow a paragraph style, through a linked
        # one; no paragraph style follows a character style.
        $family = @{}
        foreach ($name in $cchains.Keys) { $family[$name] = $cchains[$name] }
        if ($kind -eq "paragraph") { foreach ($name in $chains.Keys) { $family[$name] = $chains[$name] } }
        $safter = @{}
        foreach ($name in $family.Keys) {
          if ($family[$name] -contains $style) {
            $font = $doc.Styles.Item($name).Font
            $safter[$name] = @([int]$font.Color, [int]$font.Underline)
          }
        }
        $arun = @{}
        foreach ($name in $runs.Keys) {
          if ($cchains[$name] -contains $style) { $arun[$name] = Get-RestyleRuns $doc $name }
        }
      } finally { $doc.Close(0) }
      $rec = [ordered]@{ own = 0; based_on_it = 0; coloured = 0; partly_coloured = 0; notes = @(); failures = @() }
      # Each style based on the changed one takes each new value it does
      # not set itself, or a style between them sets.
      foreach ($name in ($safter.Keys | Sort-Object)) {
        $wantC = if (Test-Between $family[$name] $style $sets) { $colour[$name] } else { $script:RestyleColour }
        $wantU = if (Test-Between $family[$name] $style $usets) { $uline[$name] } else { 1 }
        if ($safter[$name][0] -ne $wantC) { $rec.failures += "style $name has colour $($safter[$name][0]), expected $wantC" }
        if ($safter[$name][1] -ne $wantU) { $rec.failures += "style $name has underline $($safter[$name][1]), expected $wantU" }
      }
      # Paragraphs holding a run that follows the changed style.
      $holding = @{}
      foreach ($name in $arun.Keys) {
        $b = $runs[$name]; $a = $arun[$name]
        foreach ($run in $b) { foreach ($k in $run.keys) { $holding[$k] = $true } }
        if ($a.Count -ne $b.Count) {
          $rec.failures += "$($a.Count) runs in $name after the change, $($b.Count) before"
          continue
        }
        for ($i = 0; $i -lt $b.Count; $i += 1) {
          Test-RestyleItem $rec $b[$i] $a[$i] ($name -eq $style) (Test-Between $cchains[$name] $style $sets) (Test-Between $cchains[$name] $style $usets) (Get-RunColour $b[$i])
        }
      }
      # Paragraphs holding a run that keeps a colour, or an underline, which
      # its character style's chain sets short of the changed style.
      $ckept = @{}; $ukept = @{}
      foreach ($name in $runs.Keys) {
        $c = Test-Between $cchains[$name] $style $sets
        $u = Test-Between $cchains[$name] $style $usets
        foreach ($run in $runs[$name]) {
          foreach ($k in $run.keys) {
            if ($c) { $ckept[$k] = $true }
            if ($u) { $ukept[$k] = $true }
          }
        }
      }
      if ($after.Count -ne $before.Count) {
        $rec.failures += "the document has $($after.Count) paragraphs after the change, $($before.Count) before"
      } else {
        for ($i = 0; $i -lt $before.Count; $i += 1) {
          $b = $before[$i]; $a = $after[$i]
          if ($kind -eq "paragraph" -and $chains[$b.style] -contains $style) {
            Test-RestyleItem $rec $b $a ($b.style -eq $style) (Test-Between $chains[$b.style] $style $sets) (Test-Between $chains[$b.style] $style $usets) $colour[$b.style] $ckept.ContainsKey($b.key) $ukept.ContainsKey($b.key)
          } elseif ($holding.ContainsKey($b.key)) {
            continue
          } elseif ($a.underline -ne $b.underline -or $a.colour -ne $b.colour) {
            $rec.failures += "changed, though its style is not based on it: $($b.where) ($($b.style)): '$($b.text)'"
          }
          # The text after a run-in heading that carries the heading's
          # colour itself, and not by a character style, whose runs are
          # checked on their own.
          if ($kind -eq "paragraph" -and $b.start -ne $null -and -not $styled.ContainsKey($b.key)) {
            $h = $before[$i - 1]
            if ($chains[$h.style] -contains $style -and $after[$i - 1].colour -ne $h.colour -and
                $b.start -eq $h.colour -and $b.start -ne $colour[$b.style] -and $a.start -eq $b.start) {
              $rec.failures += "starts in the old colour of the run-in heading before it: $($b.where) ($($b.style)): '$($b.text)'"
            }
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
