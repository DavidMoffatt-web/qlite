# make-bench-test.ps1: fill a folder with small, medium and large files of every type qlite
# previews, for compare-quicklook.ps1 and bench.ps1.
#
#   .\make-bench-test.ps1                       # writes ".\Bench Test" next to this script
#   .\make-bench-test.ps1 -Out D:\bench -Copy D:\more-samples
#
# Office files (docx, doc, rtf, odt, pdf, xlsx, xlsb, xls, ods, pptx, ppt) are made by Word, Excel and
# PowerPoint through COM when Office is installed, so they look like real-world files; without
# Office those types are skipped with a warning. Images are drawn with System.Drawing. Text,
# CSV, TSV, log, Markdown, JSON, XML, HTML, YAML, INI, source code, calendar, contact and email
# files are written directly. Types nothing on Windows can write (heic, webp, msg, and any
# others) are copied from -Copy folders.
# The generated files are not meant to be committed.

param(
  [string]$Out = "",
  [string[]]$Copy = @(),
  [switch]$NoLarge
)
$ErrorActionPreference = "Stop"
# "powershell -File script.ps1 -Copy a,b" passes the list as ONE string "a,b"; split it here.
$Copy = @($Copy | ForEach-Object { $_ -split ',' } | ForEach-Object { $_.Trim().Trim('"') } | Where-Object { $_ })
$here = Split-Path -Parent $MyInvocation.MyCommand.Path
if (-not $Out) { $Out = Join-Path $here "Bench Test" }
New-Item -ItemType Directory -Force -Path $Out | Out-Null
$Out = (Resolve-Path -LiteralPath $Out).Path
$rand = New-Object System.Random 42
$utf8 = New-Object System.Text.UTF8Encoding $false

# A plain [string]: a PSObject-wrapped path passed to Word over COM makes ExportAsFixedFormat hang.
function P($name) { [string](Join-Path $Out $name) }
function Say($m) { Write-Host $m }

$words = "the quarterly report shows revenue growth across every region while costs stayed flat and the team shipped two major releases on time with fewer defects than last year customers asked for faster previews lower memory and better search".Split(' ')
function Sentence([int]$n) { ((1..$n | ForEach-Object { $words[$rand.Next($words.Length)] }) -join ' ') + '.' }
function Paragraph { ((1..(3 + $rand.Next(4))) | ForEach-Object { $s = Sentence (8 + $rand.Next(10)); $s.Substring(0,1).ToUpper() + $s.Substring(1) }) -join ' ' }

# size name -> scale. Large files are big on purpose: they show how each viewer copes.
$sizes = [ordered]@{ small = 1; medium = 20; large = 200 }
if ($NoLarge) { $sizes.Remove("large") }

# ------------------------------------------------------------------------------------------------
# Text family
# ------------------------------------------------------------------------------------------------
function Write-Lines($path, [scriptblock]$line, [long]$targetBytes) {
  $w = New-Object System.IO.StreamWriter($path, $false, $utf8, 1MB)
  # Count bytes ourselves: BaseStream.Length lags the writer's buffer.
  try { $i = 0; $n = 0L; while ($n -lt $targetBytes) { $s = [string](& $line $i); $w.WriteLine($s); $n += $utf8.GetByteCount($s) + 2; $i++ } } finally { $w.Close() }
}
Say "text, log, csv, md, json, xml"
$t0 = [datetime]"2026-11-01"
$levels = "INFO", "INFO", "INFO", "WARN", "ERROR", "DEBUG"
$logSizes = [ordered]@{ small = 64KB; medium = 20MB; large = 300MB }
$csvSizes = [ordered]@{ small = 20KB; medium = 5MB; large = 100MB }
$txtSizes = [ordered]@{ small = 4KB; medium = 1MB; large = 30MB }
foreach ($s in $sizes.Keys) {
  Write-Lines (P "notes-$s.txt") { param($i) Paragraph } $txtSizes[$s]
  Write-Lines (P "server-$s.log") { param($i) "{0:yyyy-MM-ddTHH:mm:ss.fff} {1,-5} [worker-{2}] request {3} handled in {4} ms path=/api/v1/items/{5}" -f $t0.AddMilliseconds($i * 137), $levels[$i % 6], ($i % 16), (100000 + $i), $rand.Next(4000), $rand.Next(99999) } $logSizes[$s]
  Write-Lines (P "orders-$s.csv") { param($i) if ($i -eq 0) { "id,date,customer,region,product,qty,price,total" } else { $q = 1 + $rand.Next(50); $pr = [math]::Round($rand.NextDouble() * 500, 2); "$i,{0:yyyy-MM-dd},Customer {1},{2},SKU-{3},$q,$pr,{4}" -f $t0.AddDays(-($i % 700)), $rand.Next(5000), ("North","South","East","West")[$i % 4], (1000 + $rand.Next(9000)), [math]::Round($q * $pr, 2) } } $csvSizes[$s]
}
foreach ($s in $sizes.Keys) {
  $n = @{ small = 5; medium = 120; large = 1500 }[$s]
  $sb = New-Object System.Text.StringBuilder
  for ($i = 1; $i -le $n; $i++) {
    [void]$sb.AppendLine("## Section $i").AppendLine().AppendLine((Paragraph)).AppendLine()
    if ($i % 3 -eq 0) { [void]$sb.AppendLine("- **Point A:** " + (Sentence 8)).AppendLine("- *Point B:* " + (Sentence 6)).AppendLine("- ``code`` " + (Sentence 5)).AppendLine() }
    if ($i % 5 -eq 0) { [void]$sb.AppendLine("| Region | Sales | Growth |").AppendLine("|---|---:|---:|").AppendLine("| North | 1,204 | 4% |").AppendLine("| South | 988 | 7% |").AppendLine() }
    if ($i % 7 -eq 0) { [void]$sb.AppendLine('```rust').AppendLine('fn main() { println!("hello"); }').AppendLine('```').AppendLine() }
  }
  [IO.File]::WriteAllText((P "readme-$s.md"), "# Bench document`n`n" + $sb.ToString(), $utf8)

  $n = @{ small = 10; medium = 5000; large = 60000 }[$s]
  $items = for ($i = 0; $i -lt $n; $i++) { '  {"id": ' + $i + ', "name": "Item ' + $i + '", "price": ' + $rand.Next(10000) / 100 + ', "tags": ["a", "b"], "active": ' + ($(if ($i % 2) { "true" } else { "false" })) + ', "note": "' + (Sentence 6) + '"}' }
  [IO.File]::WriteAllText((P "data-$s.json"), "[`n" + ($items -join ",`n") + "`n]`n", $utf8)
  $items = for ($i = 0; $i -lt $n; $i++) { "  <item id=`"$i`" active=`"$($i % 2)`"><name>Item $i</name><price>$($rand.Next(10000) / 100)</price><note>$(Sentence 6)</note></item>" }
  [IO.File]::WriteAllText((P "data-$s.xml"), "<?xml version=`"1.0`" encoding=`"utf-8`"?>`n<items>`n" + ($items -join "`n") + "`n</items>`n", $utf8)
}

# Other text types qlite shows: tsv (grid), html, yaml, ini and source code (text view).
Say "tsv, html, yaml, ini, py, rs"
$tsvSizes = [ordered]@{ small = 20KB; medium = 5MB; large = 100MB }
foreach ($s in $sizes.Keys) {
  Write-Lines (P "orders-$s.tsv") { param($i) if ($i -eq 0) { "id`tdate`tcustomer`tregion`tqty`tprice" } else { "$i`t{0:yyyy-MM-dd}`tCustomer {1}`t{2}`t{3}`t{4}" -f $t0.AddDays(-($i % 700)), $rand.Next(5000), ("North","South","East","West")[$i % 4], (1 + $rand.Next(50)), $rand.Next(50000) } } $tsvSizes[$s]
  $n = @{ small = 5; medium = 400; large = 5000 }[$s]
  $body = (1..$n | ForEach-Object { "<h2>Section $_</h2>`n<p>$(Paragraph)</p>`n<ul><li>$(Sentence 6)</li><li>$(Sentence 6)</li></ul>" }) -join "`n"
  [IO.File]::WriteAllText((P "page-$s.html"), "<!doctype html>`n<html><head><meta charset=`"utf-8`"><title>Bench page</title><style>body{font-family:sans-serif}</style></head><body>`n<h1>Bench page</h1>`n$body`n</body></html>`n", $utf8)
  $n = @{ small = 10; medium = 2000; large = 30000 }[$s]
  [IO.File]::WriteAllText((P "config-$s.yaml"), "items:`n" + ((0..($n - 1) | ForEach-Object { "  - id: $_`n    name: Item $_`n    active: $(($_ % 2) -eq 0)`n    note: `"$(Sentence 5)`"" }) -join "`n") + "`n", $utf8)
  [IO.File]::WriteAllText((P "settings-$s.ini"), ((0..([math]::Max(1, $n / 10) - 1) | ForEach-Object { "[section$_]`nname=Item $_`nenabled=true`npath=C:\Data\item$_`n" }) -join "`n"), $utf8)
  [IO.File]::WriteAllText((P "script-$s.py"), "import sys`n`n" + ((0..($n / 2) | ForEach-Object { "def handler_$_(items):`n    `"`"`"$(Sentence 8)`"`"`"`n    total = 0`n    for item in items:`n        if item.get('active'):`n            total += item['price'] * $($_ % 7 + 1)`n    return total`n" }) -join "`n"), $utf8)
  [IO.File]::WriteAllText((P "lib-$s.rs"), "use std::collections::HashMap;`n`n" + ((0..($n / 2) | ForEach-Object { "/// $(Sentence 8)`npub fn handler_$_(items: &[(String, f64)]) -> f64 {`n    let mut seen = HashMap::new();`n    for (name, price) in items {`n        *seen.entry(name.clone()).or_insert(0.0) += price * $($_ % 7 + 1).0;`n    }`n    seen.values().sum()`n}`n" }) -join "`n"), $utf8)
}

# ------------------------------------------------------------------------------------------------
# Calendar, contacts, email
# ------------------------------------------------------------------------------------------------
Say "ics, vcf, eml"
foreach ($s in $sizes.Keys) {
  $n = @{ small = 1; medium = 50; large = 2000 }[$s]
  $ev = for ($i = 0; $i -lt $n; $i++) {
    $st = $t0.AddHours(9 + 24 * $i)
    "BEGIN:VEVENT`r`nUID:bench-$i@example.com`r`nDTSTAMP:20261101T090000Z`r`nDTSTART:{0:yyyyMMddTHHmmss}Z`r`nDTEND:{1:yyyyMMddTHHmmss}Z`r`nSUMMARY:Planning meeting $i`r`nLOCATION:Room $($i % 12)`r`nDESCRIPTION:$(Sentence 12)`r`nORGANIZER;CN=Alex Example:mailto:alex@example.com`r`nATTENDEE;CN=Sam Example:mailto:sam@example.com`r`nEND:VEVENT" -f $st, $st.AddHours(1)
  }
  [IO.File]::WriteAllText((P "calendar-$s.ics"), "BEGIN:VCALENDAR`r`nVERSION:2.0`r`nPRODID:-//qlite bench//EN`r`n" + ($ev -join "`r`n") + "`r`nEND:VCALENDAR`r`n", $utf8)

  $n = @{ small = 1; medium = 100; large = 3000 }[$s]
  $vc = for ($i = 0; $i -lt $n; $i++) { "BEGIN:VCARD`r`nVERSION:3.0`r`nFN:Person $i Example`r`nN:Example;Person $i;;;`r`nORG:Example Ltd`r`nTITLE:Engineer`r`nTEL;TYPE=WORK:+44 20 7946 $('{0:D4}' -f ($i % 10000))`r`nEMAIL:person$i@example.com`r`nADR;TYPE=WORK:;;$i High Street;London;;N1 1AA;UK`r`nEND:VCARD" }
  [IO.File]::WriteAllText((P "contacts-$s.vcf"), ($vc -join "`r`n") + "`r`n", $utf8)
}

# ------------------------------------------------------------------------------------------------
# Images (System.Drawing)
# ------------------------------------------------------------------------------------------------
Say "png, jpg, gif, bmp, tif"
Add-Type -AssemblyName System.Drawing
function New-Picture([int]$w, [int]$h, [int]$seed) {
  $b = New-Object System.Drawing.Bitmap $w, $h
  $g = [System.Drawing.Graphics]::FromImage($b)
  $g.SmoothingMode = "AntiAlias"
  $r = New-Object System.Random $seed
  $rect = New-Object System.Drawing.Rectangle 0, 0, $w, $h
  $lg = New-Object System.Drawing.Drawing2D.LinearGradientBrush $rect, ([System.Drawing.Color]::FromArgb(30, 60, 120)), ([System.Drawing.Color]::FromArgb(240, 180, 90)), 35.0
  $g.FillRectangle($lg, $rect)
  for ($i = 0; $i -lt 300; $i++) {
    $c = [System.Drawing.Color]::FromArgb(90 + $r.Next(120), $r.Next(256), $r.Next(256), $r.Next(256))
    $br = New-Object System.Drawing.SolidBrush $c
    $d = 10 + $r.Next([int]($w / 6))
    $g.FillEllipse($br, $r.Next($w), $r.Next($h), $d, $d)
    $br.Dispose()
  }
  $font = New-Object System.Drawing.Font "Segoe UI", ([single]([math]::Max(12, $h / 20)))
  $g.DrawString("qlite bench $($w)x$h", $font, [System.Drawing.Brushes]::White, 20, 20)
  $g.Dispose()
  return $b
}
$imgSizes = [ordered]@{ small = @(800, 600); medium = @(3000, 2000); large = @(8000, 6000) }
foreach ($s in $sizes.Keys) {
  $b = New-Picture $imgSizes[$s][0] $imgSizes[$s][1] 7
  $b.Save((P "photo-$s.png"), [System.Drawing.Imaging.ImageFormat]::Png)
  $b.Save((P "photo-$s.jpg"), [System.Drawing.Imaging.ImageFormat]::Jpeg)
  $b.Save((P "photo-$s.bmp"), [System.Drawing.Imaging.ImageFormat]::Bmp)
  $b.Save((P "photo-$s.gif"), [System.Drawing.Imaging.ImageFormat]::Gif)
  $b.Dispose()
}
# Multi-page TIFF: a scanned-document stand-in.
$tifCodec = [System.Drawing.Imaging.ImageCodecInfo]::GetImageEncoders() | Where-Object MimeType -eq "image/tiff"
$enc = [System.Drawing.Imaging.Encoder]::SaveFlag
foreach ($s in $sizes.Keys) {
  $pages = @{ small = 1; medium = 12; large = 60 }[$s]
  $first = New-Picture 1700 2200 1
  $ep = New-Object System.Drawing.Imaging.EncoderParameters 2
  $ep.Param[0] = New-Object System.Drawing.Imaging.EncoderParameter $enc, ([long][System.Drawing.Imaging.EncoderValue]::MultiFrame)
  $ep.Param[1] = New-Object System.Drawing.Imaging.EncoderParameter ([System.Drawing.Imaging.Encoder]::Compression), ([long][System.Drawing.Imaging.EncoderValue]::CompressionLZW)
  $first.Save((P "scan-$s.tif"), $tifCodec, $ep)
  for ($i = 2; $i -le $pages; $i++) {
    $pg = New-Picture 1700 2200 $i
    $ep.Param[0] = New-Object System.Drawing.Imaging.EncoderParameter $enc, ([long][System.Drawing.Imaging.EncoderValue]::FrameDimensionPage)
    $first.SaveAdd($pg, $ep)
    $pg.Dispose()
  }
  $ep.Param[0] = New-Object System.Drawing.Imaging.EncoderParameter $enc, ([long][System.Drawing.Imaging.EncoderValue]::Flush)
  $first.SaveAdd($ep)
  $first.Dispose()
}

# ------------------------------------------------------------------------------------------------
# Office (COM)
# ------------------------------------------------------------------------------------------------
function Try-Com($progId) { try { New-Object -ComObject $progId } catch { $null } }

$word = Try-Com "Word.Application"
if ($word) {
  Say "docx, doc, rtf, odt, pdf (Word)"
  $word.Visible = $false; $word.DisplayAlerts = 0
  try {
    foreach ($s in $sizes.Keys) {
      $pages = $sizes[$s]
      $d = $word.Documents.Add()
      $sel = $word.Selection
      $sel.Style = $d.Styles.Item(-2); $sel.TypeText("Bench report ($s)"); $sel.TypeParagraph()
      for ($p = 1; $p -le $pages; $p++) {
        $sel.Style = $d.Styles.Item(-3); $sel.TypeText("Section $p"); $sel.TypeParagraph()
        $sel.Style = $d.Styles.Item(-1)
        for ($k = 0; $k -lt 4; $k++) { $sel.TypeText((Paragraph)); $sel.TypeParagraph() }
        if ($p % 2 -eq 1) {
          $t = $d.Tables.Add($sel.Range, 5, 4); $t.Borders.Enable = $true
          for ($r = 1; $r -le 5; $r++) { for ($c = 1; $c -le 4; $c++) { $t.Cell($r, $c).Range.Text = $(if ($r -eq 1) { "Col $c" } else { "$($rand.Next(1000))" }) } }
          $sel.EndKey(6) | Out-Null; $sel.TypeParagraph()
        }
        if ($p % 3 -eq 0) {
          $pic = Join-Path $env:TEMP "qlb-pic.png"; $b = New-Picture 640 360 $p; $b.Save($pic); $b.Dispose()
          $sel.InlineShapes.AddPicture($pic) | Out-Null; $sel.TypeParagraph()
        }
        $sel.InsertBreak(7)
      }
      $d.SaveAs2([ref](P "report-$s.docx"), [ref]16)
      $d.SaveAs2([ref](P "report-$s.doc"), [ref]0)
      $d.SaveAs2([ref](P "report-$s.rtf"), [ref]6)
      $d.SaveAs2([ref](P "report-$s.odt"), [ref]23)
      $d.ExportAsFixedFormat((P "report-$s.pdf"), 17)
      $d.Close([ref]0)
    }
  } finally { $word.Quit(); [void][Runtime.InteropServices.Marshal]::ReleaseComObject($word) }
} else { Write-Warning "Word not installed: no docx/doc/rtf/odt/pdf generated" }

$excel = Try-Com "Excel.Application"
if ($excel) {
  Say "xlsx, xls, ods (Excel)"
  $excel.Visible = $false; $excel.DisplayAlerts = $false
  try {
    $rowsFor = @{ small = 50; medium = 5000; large = 60000 }
    foreach ($s in $sizes.Keys) {
      $wb = $excel.Workbooks.Add()
      $ws = $wb.Worksheets.Item(1); $ws.Name = "Orders"
      $n = $rowsFor[$s]; $cols = 10
      $data = New-Object 'object[,]' $n, $cols
      $hdr = "Id", "Date", "Customer", "Region", "Product", "Qty", "Price", "Total", "Status", "Notes"
      for ($c = 0; $c -lt $cols; $c++) { $data[0, $c] = $hdr[$c] }
      for ($r = 1; $r -lt $n; $r++) {
        $q = 1 + $rand.Next(50); $pr = [math]::Round($rand.NextDouble() * 500, 2)
        $data[$r, 0] = $r; $data[$r, 1] = $t0.AddDays(-($r % 700)).ToOADate(); $data[$r, 2] = "Customer $($rand.Next(5000))"
        $data[$r, 3] = ("North", "South", "East", "West")[$r % 4]; $data[$r, 4] = "SKU-$(1000 + $rand.Next(9000))"
        $data[$r, 5] = $q; $data[$r, 6] = $pr; $data[$r, 7] = [math]::Round($q * $pr, 2)
        $data[$r, 8] = ("Open", "Shipped", "Paid")[$r % 3]; $data[$r, 9] = Sentence 5
      }
      $ws.Range($ws.Cells.Item(1, 1), $ws.Cells.Item($n, $cols)).Value2 = $data
      $ws.Range("B:B").NumberFormat = "yyyy-mm-dd"; $ws.Range("G:H").NumberFormat = "#,##0.00"
      $ws.Rows.Item(1).Font.Bold = $true; $ws.Range("A1:J1").Interior.Color = 0xEEDDCC
      $ws.Columns.AutoFit() | Out-Null
      $s2 = $wb.Worksheets.Add([Type]::Missing, $ws); $s2.Name = "Summary"
      $s2.Range("A1").Value2 = "Region"; $s2.Range("B1").Value2 = "Total"
      $i = 2; foreach ($reg in "North", "South", "East", "West") { $s2.Cells.Item($i, 1).Value2 = $reg; $s2.Cells.Item($i, 2).Formula = "=SUMIF(Orders!D:D,`"$reg`",Orders!H:H)"; $i++ }
      $ws.Activate()
      $wb.SaveAs((P "sales-$s.xlsx"), 51)
      $wb.SaveAs((P "sales-$s.xlsb"), 50)
      $wb.SaveAs((P "sales-$s.xls"), 56)
      $wb.SaveAs((P "sales-$s.ods"), 60)
      $wb.Close($false)
    }
  } finally { $excel.Quit(); [void][Runtime.InteropServices.Marshal]::ReleaseComObject($excel) }
} else { Write-Warning "Excel not installed: no xlsx/xls/ods generated" }

$ppt = Try-Com "PowerPoint.Application"
if ($ppt) {
  Say "pptx, ppt (PowerPoint)"
  try {
    $slidesFor = @{ small = 3; medium = 30; large = 150 }
    foreach ($s in $sizes.Keys) {
      $pres = $ppt.Presentations.Add(0)   # no window
      for ($i = 1; $i -le $slidesFor[$s]; $i++) {
        $sl = $pres.Slides.Add($i, 2)     # title and content
        $sl.Shapes.Item(1).TextFrame.TextRange.Text = "Quarterly review $i"
        $sl.Shapes.Item(2).TextFrame.TextRange.Text = ((1..4 | ForEach-Object { Sentence 8 }) -join "`r")
        if ($i % 3 -eq 0) {
          $pic = Join-Path $env:TEMP "qlb-pic.png"; $b = New-Picture 800 450 $i; $b.Save($pic); $b.Dispose()
          $sl.Shapes.AddPicture($pic, 0, -1, 420, 200, 280, 158) | Out-Null
        }
      }
      $pres.SaveAs((P "deck-$s.pptx"), 24)
      $pres.SaveAs((P "deck-$s.ppt"), 1)
      $pres.Close()
    }
  } finally { $ppt.Quit(); [void][Runtime.InteropServices.Marshal]::ReleaseComObject($ppt) }
} else { Write-Warning "PowerPoint not installed: no pptx/ppt generated" }

# ------------------------------------------------------------------------------------------------
# Email (.eml written directly; attachments are the files made above)
# ------------------------------------------------------------------------------------------------
function B64File($path) { if (Test-Path -LiteralPath $path) { [Convert]::ToBase64String([IO.File]::ReadAllBytes($path)) -replace '(.{76})', "`$1`r`n" } }
function Write-Eml($name, $html, $attach) {
  $bd = "----=_qlite_bench_" + $rand.Next()
  $sb = New-Object System.Text.StringBuilder
  [void]$sb.Append("From: Alex Example <alex@example.com>`r`nTo: Sam Example <sam@example.com>`r`nSubject: Bench mail $name`r`nDate: Mon, 30 Nov 2026 09:00:00 +0000`r`nMIME-Version: 1.0`r`nContent-Type: multipart/mixed; boundary=`"$bd`"`r`n`r`n")
  [void]$sb.Append("--$bd`r`nContent-Type: text/html; charset=utf-8`r`n`r`n$html`r`n")
  foreach ($a in $attach) {
    $b = B64File $a; if (-not $b) { continue }
    $fn = Split-Path -Leaf $a
    [void]$sb.Append("--$bd`r`nContent-Type: application/octet-stream; name=`"$fn`"`r`nContent-Disposition: attachment; filename=`"$fn`"`r`nContent-Transfer-Encoding: base64`r`n`r`n$b`r`n")
  }
  [void]$sb.Append("--$bd--`r`n")
  [IO.File]::WriteAllText((P $name), $sb.ToString(), $utf8)
}
Say "eml"
Write-Eml "mail-small.eml" ("<p>" + (Paragraph) + "</p>") @()
Write-Eml "mail-medium.eml" ((1..30 | ForEach-Object { "<h3>Item $_</h3><p>" + (Paragraph) + "</p>" }) -join "") @((P "photo-small.jpg"), (P "report-small.docx"))
Write-Eml "mail-large.eml" ((1..200 | ForEach-Object { "<p>" + (Paragraph) + "</p>" }) -join "") @((P "photo-medium.jpg"), (P "sales-medium.xlsx"), (P "report-medium.pdf"))

# ------------------------------------------------------------------------------------------------
# Zip
# ------------------------------------------------------------------------------------------------
Say "zip"
Compress-Archive -Force -DestinationPath (P "archive-small.zip") -LiteralPath (P "notes-small.txt"), (P "photo-small.png")
Compress-Archive -Force -DestinationPath (P "archive-medium.zip") -LiteralPath (Get-ChildItem -LiteralPath $Out -File | Where-Object { $_.Name -like "*-small.*" -and $_.Extension -ne ".zip" }).FullName
if ($sizes.Contains("large")) {
  Compress-Archive -Force -DestinationPath (P "archive-large.zip") -LiteralPath (Get-ChildItem -LiteralPath $Out -File | Where-Object { $_.Name -like "*-medium.*" -and $_.Extension -ne ".zip" }).FullName
}

# ------------------------------------------------------------------------------------------------
# Copies of real files for types nothing here can write (heic, msg) and anything else given
# ------------------------------------------------------------------------------------------------
foreach ($dir in $Copy) {
  if (-not (Test-Path -LiteralPath $dir)) { Write-Warning "Not found: $dir"; continue }
  Get-ChildItem -LiteralPath $dir -File | ForEach-Object {
    $dest = P $_.Name
    if (-not (Test-Path -LiteralPath $dest)) { Copy-Item -LiteralPath $_.FullName -Destination $dest; Say "copied $($_.Name)" }
  }
}

Get-ChildItem -LiteralPath $Out -File | Sort-Object Extension, Length |
  Format-Table @{n = "Type"; e = { $_.Extension.TrimStart('.') } }, Name, @{n = "Size"; e = { if ($_.Length -ge 1MB) { "{0:N1} MB" -f ($_.Length / 1MB) } else { "{0:N0} KB" -f ($_.Length / 1KB) } } } -AutoSize
