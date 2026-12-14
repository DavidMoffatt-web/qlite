# Usage: .\bench.ps1 -Files C:\path\a.pdf,C:\path\b.xlsx -Runs 5 [-SkipHelper] [-Scroll]
#
# -Scroll also times the scroll path (--bench-scroll): End from the top until the view settles,
# then 20 Page Ups, in the document layer only. These numbers have no budget; compare them
# between builds. They go to qlite-bench-scroll.csv next to qlite-bench.csv.
#
# Checks the budget (the same numbers and rules as qlite::bench in src/bench.rs):
#   Viewer, per file: median time to first pixel under 150 ms, worst peak working set under 40 MB.
#   Helper, idle:     private bytes under 5 MB.
# Exit code 0 when everything passes, 1 otherwise.
param([string[]]$Files = @(".\samples\test.pdf", ".\samples\test.xlsx"), [int]$Runs = 5, [switch]$SkipHelper, [switch]$Scroll)
# "powershell -File" passes -Files a,b as ONE comma-joined string; split it back into paths.
$Files = @($Files | ForEach-Object { $_ -split ',' } | Where-Object { $_ })

$BudgetTtfpMs          = 150
$BudgetPeakWsMB        = 40
$BudgetHelperPrivateMB = 5

$here  = Split-Path -Parent $MyInvocation.MyCommand.Path
$exe   = Join-Path $here "qlite.exe"
# The Viewer writes its bench rows and trace to AppData\LocalLow\qlite (beside %LOCALAPPDATA%).
$logs  = if ($env:LOCALAPPDATA) { Join-Path (Split-Path -Parent $env:LOCALAPPDATA) "LocalLow\qlite" } else { $here }
$csv   = Join-Path $logs "qlite-bench.csv"
$trace = Join-Path $logs "qlite-trace.log"
$scrollCsv = Join-Path $logs "qlite-bench-scroll.csv"
Remove-Item $csv, $trace, $scrollCsv -ErrorAction SilentlyContinue
$allPass = $true

function Verdict([bool]$ok) { if ($ok) { "PASS" } else { "FAIL" } }

# --- Viewer: one --bench run per file per round --------------------------------------------
foreach ($f in $Files) {
  if (-not (Test-Path -LiteralPath $f)) { Write-Warning "Not found: $f"; continue }
  1..$Runs | ForEach-Object {
    $mode = if ($Scroll) { "--bench-scroll" } else { "--bench" }
    Start-Process -FilePath $exe -ArgumentList "`"$f`"", $mode -Wait
  }
}

if (Test-Path $csv) {
  $rows = Import-Csv $csv -Header File,TtfpMs,PeakWorkingSetMB,PrivateMB
  $results = $rows | Group-Object File | ForEach-Object {
    $g = $_.Group
    $ttfp = ($g.TtfpMs | ForEach-Object {[double]$_} | Sort-Object)[[int][math]::Floor($g.Count/2)]
    $peak = ($g.PeakWorkingSetMB | ForEach-Object {[double]$_} | Measure-Object -Maximum).Maximum
    $priv = ($g.PrivateMB | ForEach-Object {[double]$_} | Measure-Object -Maximum).Maximum
    $ok = ($ttfp -lt $BudgetTtfpMs) -and ($peak -lt $BudgetPeakWsMB)
    if (-not $ok) { $script:allPass = $false }
    [pscustomobject]@{
      File          = $_.Name
      Runs          = $g.Count
      TtfpMs_median = $ttfp
      Ttfp          = Verdict ($ttfp -lt $BudgetTtfpMs)
      PeakWS_MB     = $peak
      PeakWS        = Verdict ($peak -lt $BudgetPeakWsMB)
      Private_MB    = $priv
      Result        = Verdict $ok
    }
  }
  Write-Host "Viewer budget: time to first pixel < $BudgetTtfpMs ms (median), peak working set < $BudgetPeakWsMB MB (worst run)"
  $results | Format-Table File,Runs,TtfpMs_median,Ttfp,PeakWS_MB,PeakWS,Private_MB,Result -AutoSize
} else {
  Write-Warning "No bench rows written to $csv"
  $allPass = $false
}

# Scroll path: medians per file (no budget, for comparing builds).
if ($Scroll) {
  if (Test-Path $scrollCsv) {
    $median = { param($xs) ($xs | ForEach-Object {[double]$_} | Sort-Object)[[int][math]::Floor(@($xs).Count/2)] }
    Import-Csv $scrollCsv -Header File,EndMs,PageUpMs,EndViews,PeakWorkingSetMB,PrivateMB | Group-Object File | ForEach-Object {
      $g = $_.Group
      [pscustomobject]@{
        File          = $_.Name
        Runs          = $g.Count
        EndMs_median  = & $median $g.EndMs
        PageUp20_ms   = & $median $g.PageUpMs
        EndViews      = ($g.EndViews | Select-Object -First 1)
        PeakWS_MB     = ($g.PeakWorkingSetMB | ForEach-Object {[double]$_} | Measure-Object -Maximum).Maximum
        Private_MB    = ($g.PrivateMB | ForEach-Object {[double]$_} | Measure-Object -Maximum).Maximum
      }
    } | Format-Table -AutoSize | Out-String | Write-Host
  } else {
    Write-Warning "No scroll rows written to $scrollCsv"
  }
}

# Load-to-paint gap per run, from the trace log (--bench implies --trace): "loaded" to "paint begin".
if (Test-Path $trace) {
  $gaps = @(); $loaded = $null
  foreach ($line in Get-Content $trace) {
    if ($line -match '^\s*(\d+(?:\.\d+)?)\s+(.*)$') {
      $ms = [double]$matches[1]; $msg = $matches[2]
      if ($msg -like 'start *')      { $loaded = $null }
      elseif ($msg -like 'loaded *') { $loaded = $ms }
      elseif ($msg -eq 'paint begin' -and $null -ne $loaded) { $gaps += ($ms - $loaded); $loaded = $null }
    }
  }
  if ($gaps.Count) {
    $median = ($gaps | Sort-Object)[[int][math]::Floor($gaps.Count/2)]
    Write-Host ("Load to first paint: median {0:N1} ms over {1} runs (full timeline in {2})`n" -f $median, $gaps.Count, $trace)
  }
}

# --- Helper: idle private bytes --------------------------------------------------------------
if (-not $SkipHelper) {
  # A Helper already running in this session counts as idle; otherwise start one and stop it after.
  $isHelper = { param($p) $p.CommandLine -notmatch '\.exe"?\s+\S' -or $p.CommandLine -match '\s--helper\b' }
  $existing = Get-CimInstance Win32_Process -Filter "Name='qlite.exe'" |
    Where-Object { $_.SessionId -eq (Get-Process -Id $PID).SessionId -and (& $isHelper $_) } |
    Select-Object -First 1
  $started = $null
  if ($existing) {
    $helperPid = $existing.ProcessId
  } else {
    $started = Start-Process -FilePath $exe -ArgumentList "--helper" -PassThru
    $helperPid = $started.Id
    Start-Sleep -Seconds 3   # let it settle into its idle message loop
  }
  $proc = Get-Process -Id $helperPid -ErrorAction SilentlyContinue
  if ($proc) {
    $proc.Refresh()
    $privMB = [math]::Round($proc.PrivateMemorySize64 / 1MB, 2)
    $ok = $privMB -lt $BudgetHelperPrivateMB
    if (-not $ok) { $allPass = $false }
    $how = if ($started) { "started for this bench" } else { "already running" }
    Write-Host ("Helper idle private bytes: {0} MB (budget < {1} MB, pid {2}, {3})  {4}" -f $privMB, $BudgetHelperPrivateMB, $helperPid, $how, (Verdict $ok))
  } else {
    Write-Warning "Helper exited before it could be measured (pid $helperPid)"
    $allPass = $false
  }
  if ($started -and -not $started.HasExited) { Stop-Process -Id $started.Id -ErrorAction SilentlyContinue }
}

Write-Host ("`nOverall: {0}" -f (Verdict $allPass))
Write-Host "`nFor comparison, preview the same files in QuickLook (press Space), then run:"
Write-Host '  Get-Process QuickLook,prevhost | Select Name,Id,@{n="PrivateMB";e={[math]::Round($_.PrivateMemorySize64/1MB,1)}},@{n="WorkingSetMB";e={[math]::Round($_.WorkingSet64/1MB,1)}}'
if (-not $allPass) { exit 1 }
