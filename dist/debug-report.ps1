# Usage: .\debug-report.ps1 [-Log <path>] [-Last <minutes>]
#
# Summarises qlite-debug.log (debug mode: `[debug] enabled = true` in the settings file, or
# qlite.exe --debug). Each line of the log is one JSON object; see src/debug.rs.
#   - every Preview: file, kind, open time, time to first pixel (or swap to paint), peak
#     working set and private bytes, against the budget
#   - keys the Helper saw and why it ignored the ones it did
#   - selection lookups, Viewer starts and exits (crashes), panics
#   - Space to Preview: where the time went between the key press and the first pixel
#   - the Helper's private bytes over time (heartbeat, once a minute)
param(
  [string]$Log = $(Join-Path $(if ($env:LOCALAPPDATA) { Join-Path $env:LOCALAPPDATA "qlite" } else { "." }) "qlite-debug.log"),
  [int]$Last = 0
)

$BudgetTtfpMs = 150; $BudgetPeakWsMB = 40; $BudgetHelperPrivateMB = 5

# The Store (MSIX) build writes its log inside its package folder instead.
if (-not $PSBoundParameters.ContainsKey('Log') -and -not (Test-Path -LiteralPath $Log) -and $env:LOCALAPPDATA) {
  $packaged = Get-ChildItem -Path (Join-Path $env:LOCALAPPDATA "Packages\*\LocalCache\Local\qlite\qlite-debug.log") -ErrorAction SilentlyContinue |
    Sort-Object LastWriteTime -Descending | Select-Object -First 1
  if ($packaged) { $Log = $packaged.FullName }
}
if (-not (Test-Path -LiteralPath $Log)) { Write-Warning "No debug log at $Log. Turn on debug mode first."; exit 1 }
$rows = Get-Content -LiteralPath $Log | ForEach-Object { try { $_ | ConvertFrom-Json } catch { } }
if ($Last -gt 0) {
  $since = [DateTimeOffset]::UtcNow.AddMinutes(-$Last).ToUnixTimeMilliseconds()
  $rows = $rows | Where-Object { $_.t -ge $since }
}
function When($t) { [DateTimeOffset]::FromUnixTimeMilliseconds([int64]$t).LocalDateTime.ToString("HH:mm:ss") }
function Verdict([bool]$ok) { if ($ok) { "PASS" } else { "FAIL" } }

Write-Host "qlite debug report: $Log ($(@($rows).Count) records)`n"

# --- Previews ----------------------------------------------------------------------------------
# Pair each open/swap with the paint that followed it in the same Viewer.
$previews = @()
foreach ($g in ($rows | Where-Object role -eq 'viewer' | Group-Object pid)) {
  $pending = $null
  foreach ($r in $g.Group) {
    switch ($r.event) {
      'open' { $pending = $r }
      'swap' { $pending = $r }
      { $_ -in 'first_paint', 'swap_paint' } {
        if ($pending) {
          $ms = if ($r.event -eq 'first_paint') { $r.ttfp_ms } else { $r.swap_to_paint_ms }
          $previews += [pscustomobject]@{
            Time      = When $pending.t
            File      = if ($pending.file) { Split-Path -Leaf $pending.file } else { "" }
            Kind      = $pending.kind
            SizeKB    = if ($pending.size -ge 0) { [math]::Round($pending.size / 1KB) } else { "" }
            How       = $pending.event
            OpenMs    = $pending.open_ms
            PaintMs   = [math]::Round($r.view_ms + $r.draw_ms, 1)
            ToPixelMs = $ms
            PeakWS_MB = $r.peak_ws_mb
            Private_MB = $r.private_mb
            GDI       = $r.gdi
            Result    = Verdict (($ms -lt $BudgetTtfpMs) -and ($r.peak_ws_mb -lt $BudgetPeakWsMB))
          }
          $pending = $null
        }
      }
    }
  }
}
Write-Host "Previews (budget: < $BudgetTtfpMs ms to first pixel, < $BudgetPeakWsMB MB peak working set)"
if ($previews) { $previews | Format-Table -AutoSize } else { Write-Host "  none`n" }

# Viewer exits, with how many files each Preview showed.
$exits = $rows | Where-Object { $_.role -eq 'viewer' -and $_.event -eq 'exit' }
if ($exits) {
  Write-Host "Viewer exits"
  $exits | ForEach-Object { [pscustomobject]@{ Time = When $_.t; Pid = $_.pid; Previews = $_.previews; PeakWS_MB = $_.peak_ws_mb; Private_MB = $_.private_mb; Handles = $_.handles; GDI = $_.gdi; CpuMs = $_.cpu_ms } } | Format-Table -AutoSize
}

# --- Helper ------------------------------------------------------------------------------------
$keys = $rows | Where-Object event -eq 'key'
if ($keys) {
  Write-Host "Keys the Helper saw, by outcome"
  $keys | Group-Object key, check | ForEach-Object {
    $f = $_.Group[0]
    [pscustomobject]@{ Key = $f.key; Outcome = $f.check; Count = $_.Count; LastForeground = ($_.Group[-1]).foreground; LastFocus = ($_.Group[-1]).focus }
  } | Sort-Object Key, Outcome | Format-Table -AutoSize
}

$sel = $rows | Where-Object event -eq 'selection'
if ($sel) {
  $ms = $sel.lookup_ms | ForEach-Object { [double]$_ } | Sort-Object
  Write-Host ("Selection lookups: {0}, median {1:N1} ms, worst {2:N1} ms" -f $ms.Count, $ms[[int][math]::Floor($ms.Count / 2)], $ms[-1])
  $sel | Group-Object result | ForEach-Object { Write-Host ("  {0}: {1}" -f $_.Name, $_.Count) }
  Write-Host ""
}

# --- Space to Preview --------------------------------------------------------------------------
# Each Space the Helper took, followed to the paint it led to. Waited: in Windows' input queue
# before the hook ran (older logs have no waited_ms). Queue: hook to the worker starting the
# lookup. Lookup: asking Explorer or the dialog. Start: lookup done until a new Viewer logged
# its start (process start, plus its first read of the settings file). ToPixel: the Viewer's
# own time to first pixel, or swap to paint. Total: key in Windows' queue to pixel.
$spaces = @()
# File order is write order, so each process's steps stay in sequence.
$ordered = @($rows)
for ($i = 0; $i -lt $ordered.Count; $i++) {
  $k = $ordered[$i]
  if (-not ($k.event -eq 'key' -and $k.key -eq 'Space' -and $k.check -eq "wanted")) { continue }
  $s = $null; $how = $null; $first = $null; $vstart = $null
  for ($j = $i + 1; $j -lt $ordered.Count; $j++) {
    $r = $ordered[$j]
    if ($r.event -eq 'key' -and $r.key -eq 'Space') { break }
    if (-not $s) { if ($r.event -eq 'selection') { $s = $r }; continue }
    if (-not $how) {
      if ($r.event -in 'viewer_spawn', 'handover') { $how = $r }
      continue
    }
    if ($how.event -eq 'viewer_spawn') {
      if ($r.pid -eq $how.viewer_pid -and $r.event -eq 'start') { $vstart = $r }
      if ($r.pid -eq $how.viewer_pid -and $r.event -eq 'first_paint') { $first = $r; break }
    } elseif ($r.event -eq 'swap_paint') { $first = $r; break }
  }
  if (-not ($s -and $how -and $first)) { continue }
  $waited = if ($null -ne $k.waited_ms) { [double]$k.waited_ms } else { 0 }
  $spaces += [pscustomobject]@{
    Time    = When $k.t
    How     = if ($how.event -eq 'viewer_spawn') { 'new Viewer' } else { 'handed over' }
    Waited  = $waited
    Queue   = [math]::Round(($s.t - $k.t) - $s.lookup_ms, 1)
    Lookup  = [math]::Round($s.lookup_ms, 1)
    Start   = if ($vstart) { [math]::Round($vstart.t - $s.t, 1) } else { 0 }
    ToPixel = if ($how.event -eq 'viewer_spawn') { $first.ttfp_ms } else { $first.swap_to_paint_ms }
    Total   = [math]::Round(($first.t - $k.t) + $waited, 1)
  }
}
if ($spaces) {
  Write-Host "Space to Preview (ms; Total includes Waited)"
  $spaces | Format-Table -AutoSize
  foreach ($col in 'Waited', 'Queue', 'Lookup', 'Start', 'ToPixel', 'Total') {
    $v = @($spaces | ForEach-Object { [double]$_.$col } | Sort-Object)
    Write-Host ("  {0,-8} median {1,7:N1}   worst {2,7:N1}" -f $col, $v[[int][math]::Floor($v.Count / 2)], $v[-1])
  }
  Write-Host ""
}

$spawns = $rows | Where-Object event -eq 'viewer_spawn'
$gone   = $rows | Where-Object event -eq 'viewer_exit'
# `how` says Closed, Crashed or Killed; older logs have only the code.
$crash  = $gone | Where-Object { if ($_.how) { $_.how -eq 'Crashed' } else { $_.code -ne 0 } }
Write-Host ("Viewers started: {0}, handed a file instead: {1}, exited: {2}, crashed: {3}" -f @($spawns).Count, @($rows | Where-Object event -eq 'handover').Count, @($gone).Count, @($crash).Count)
$crash | ForEach-Object { Write-Host ("  {0} Viewer {1} exit code {2}" -f (When $_.t), $_.viewer_pid, $_.code) }

$beats = $rows | Where-Object { $_.role -eq 'helper' -and $_.event -in 'start', 'heartbeat' }
if ($beats) {
  $worst = ($beats.private_mb | Measure-Object -Maximum).Maximum
  $now = $beats[-1]
  Write-Host ("Helper private bytes: now {0} MB, worst {1} MB over {2} samples ({3}); working set now {4} MB" -f $now.private_mb, $worst, @($beats).Count, (Verdict ($worst -lt $BudgetHelperPrivateMB)), $now.ws_mb)
}
$hook = $rows | Where-Object { $_.event -in 'hook_installed', 'hook_failed' } | Select-Object -Last 1
if ($hook) { Write-Host ("Keyboard hook: {0}{1}" -f $hook.event, $(if ($hook.error) { " ($($hook.error))" })) }

# --- Problems ----------------------------------------------------------------------------------
$panics = $rows | Where-Object event -in 'panic', 'viewer_spawn_error'
if ($panics) {
  Write-Host "`nProblems"
  $panics | ForEach-Object { Write-Host ("  {0} {1} {2}: {3}{4}" -f (When $_.t), $_.role, $_.event, $_.message, $_.error) }
}
