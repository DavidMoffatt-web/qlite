# End-to-end check of [apps] quicklook_apps with the real apps: downloads portable Arke and
# RustyFiles into a scratch folder, sets their QuickLook option in their own (portable) settings,
# opens each on a sample folder, presses Space, Down and Space, and reads qlite's debug log to see
# that the preview opened, followed the selection and closed.
#
# It puts windows on the screen and presses keys: run it only when the PC is free. Your own
# qlite is stopped for the run and started again at the end. Nothing is installed; everything
# lives under -Work (delete it afterwards). QuickLook must not be running.
#
#   .\quicklook-apps-test.ps1 -Qlite C:\path\to\new\qlite.exe
param(
    [Parameter(Mandatory)][string]$Qlite,
    [string]$Work = (Join-Path $env:TEMP 'qlite-apps-e2e'),
    [ValidateSet('Both', 'Arke', 'RustyFiles')][string]$Apps = 'Both'
)
$ErrorActionPreference = 'Stop'
$Qlite = (Resolve-Path $Qlite).Path
$results = New-Object System.Collections.Generic.List[object]
$log = Join-Path $env:LOCALAPPDATA 'qlite\qlite-debug.log'

Add-Type -AssemblyName System.Windows.Forms
Add-Type @'
using System;
using System.Runtime.InteropServices;
public static class Win {
    [DllImport("user32.dll", CharSet = CharSet.Unicode)] public static extern IntPtr FindWindow(string cls, string title);
    [DllImport("user32.dll")] public static extern bool SetForegroundWindow(IntPtr h);
    [DllImport("user32.dll")] public static extern bool ShowWindow(IntPtr h, int cmd);
    [DllImport("user32.dll")] public static extern IntPtr GetForegroundWindow();
    [DllImport("user32.dll")] public static extern uint GetWindowThreadProcessId(IntPtr h, out uint pid);
    [DllImport("user32.dll")] public static extern void keybd_event(byte vk, byte scan, uint flags, UIntPtr extra);
    // Alt down and up lets this process move the foreground (the usual trick).
    public static bool Front(IntPtr h) {
        keybd_event(0x12, 0, 0, UIntPtr.Zero); keybd_event(0x12, 0, 2, UIntPtr.Zero);
        ShowWindow(h, 9);
        return SetForegroundWindow(h);
    }
}
'@

function Note($name, $ok, $detail) {
    $results.Add([pscustomobject]@{ Check = $name; Result = $(if ($ok) { 'PASS' } else { 'FAIL' }); Detail = $detail })
    Write-Host ("{0}  {1}  {2}" -f $(if ($ok) { 'PASS' } else { 'FAIL' }), $name, $detail)
}

function LogFrom([long]$at) {
    if (-not (Test-Path $log)) { return @() }
    $fs = [IO.File]::Open($log, 'Open', 'Read', 'ReadWrite')
    try {
        if ($at -gt $fs.Length) { $at = 0 } # rotated
        $fs.Seek($at, 'Begin') | Out-Null
        $text = (New-Object IO.StreamReader($fs)).ReadToEnd()
    } finally { $fs.Dispose() }
    return $text -split "`n" | Where-Object { $_ }
}
function LogSize { if (Test-Path $log) { (Get-Item $log).Length } else { 0 } }

# Waits up to $ms for a log line after $at matching every pattern.
function WaitLog([long]$at, [string[]]$patterns, [int]$ms = 4000) {
    $until = (Get-Date).AddMilliseconds($ms)
    do {
        $hit = LogFrom $at | Where-Object { $l = $_; -not ($patterns | Where-Object { $l -notlike "*$_*" }) } | Select-Object -First 1
        if ($hit) { return $hit }
        Start-Sleep -Milliseconds 150
    } while ((Get-Date) -lt $until)
    return $null
}

function WaitWindow([string]$cls, [int]$ms = 20000) {
    $until = (Get-Date).AddMilliseconds($ms)
    do {
        # [NullString]: a plain $null reaches a [string] P/Invoke argument as "" (empty titles only).
        $h = [Win]::FindWindow($cls, [NullString]::Value)
        if ($h -ne [IntPtr]::Zero) { return $h }
        Start-Sleep -Milliseconds 250
    } while ((Get-Date) -lt $until)
    return [IntPtr]::Zero
}

function Key([string]$keys) { [System.Windows.Forms.SendKeys]::SendWait($keys); Start-Sleep -Milliseconds 120 }

# The three presses and what the log must show for each.
function PressAndCheck([string]$app, [IntPtr]$hwnd, [string]$first, [string]$second) {
    [Win]::Front($hwnd) | Out-Null
    Start-Sleep -Milliseconds 400
    $fg = [Win]::GetForegroundWindow()
    Note "$app in front" ($fg -eq $hwnd) "foreground 0x$('{0:X}' -f $fg.ToInt64()), app 0x$('{0:X}' -f $hwnd.ToInt64())"

    $at = LogSize; $t = Get-Date
    Key ' '
    $line = WaitLog $at @('Pipe(Toggle', $first)
    Note "$app Space sends Toggle for $first" ([bool]$line) $(if ($line) { "{0:N0} ms" -f ((Get-Date) - $t).TotalMilliseconds } else { 'no Pipe(Toggle) line' })
    $shown = WaitLog $at @('"action"', 'Show(', $first)
    Note "$app preview opens $first" ([bool]$shown) ''
    Start-Sleep -Milliseconds 500
    $spawnErr = LogFrom $at | Where-Object { $_ -like '*viewer_spawn_error*' } | Select-Object -First 1
    Note "$app Viewer starts" (-not $spawnErr) $(if ($spawnErr) { $spawnErr } else { '' })
    Start-Sleep -Milliseconds 800
    [Win]::Front($hwnd) | Out-Null
    Start-Sleep -Milliseconds 300

    $at = LogSize
    Key '{DOWN}'
    $line = WaitLog $at @('Pipe(Switch', $second)
    Note "$app Down sends Switch for $second" ([bool]$line) $(if (-not $line) { 'no Pipe(Switch) line' } else { '' })
    $shown = WaitLog $at @('"action"', 'Show(', $second)
    Note "$app preview follows to $second" ([bool]$shown) ''
    Start-Sleep -Milliseconds 800
    [Win]::Front($hwnd) | Out-Null
    Start-Sleep -Milliseconds 300

    $at = LogSize
    Key ' '
    $line = WaitLog $at @('Pipe(Toggle', $second)
    $closed = WaitLog $at @('"action"', 'Close')
    Note "$app second Space closes the preview" ([bool]($line -and $closed)) $(if (-not $line) { 'no Pipe(Toggle)' } elseif (-not $closed) { 'no Close action' } else { '' })
}

# ---- Setup
if (Get-Process QuickLook -ErrorAction SilentlyContinue) { throw 'QuickLook is running: quit it first (it owns the pipe).' }
New-Item -ItemType Directory -Force -Path $Work | Out-Null
$samples = Join-Path $Work 'samples'
New-Item -ItemType Directory -Force -Path $samples | Out-Null
'first sample' | Set-Content (Join-Path $samples 'a.txt')
'second sample' | Set-Content (Join-Path $samples 'b.txt')
'third sample' | Set-Content (Join-Path $samples 'c.txt')

# qlite under test: a portable copy, so its settings.toml beside it wins over %APPDATA%.
$qdir = Join-Path $Work 'qlite'
New-Item -ItemType Directory -Force -Path $qdir | Out-Null
Copy-Item $Qlite (Join-Path $qdir 'qlite.exe') -Force
@'
[apps]
quicklook_apps = true

[debug]
enabled = true
'@ | Set-Content (Join-Path $qdir 'settings.toml') -Encoding UTF8
$testQlite = Join-Path $qdir 'qlite.exe'

# The user's own qlite: remembered, stopped, started again at the end.
$own = @(Get-CimInstance Win32_Process -Filter "Name = 'qlite.exe'" | Select-Object ProcessId, ExecutablePath, CommandLine)
function ArgsOf($cmd) { ($cmd -replace '^\s*("[^"]*"|\S+)\s*', '').Trim() }
# Helpers: no arguments, or --helper (a restarted one's --restart <pid> is dropped).
$ownHelpers = $own | Where-Object { $a = ArgsOf $_.CommandLine; $a -eq '' -or $a -like '--helper*' }
$own | ForEach-Object { Stop-Process -Id $_.ProcessId -Force -ErrorAction SilentlyContinue }
Start-Sleep -Milliseconds 500

try {
    $at = LogSize
    Start-Process $testQlite -ArgumentList '--helper' | Out-Null
    $line = WaitLog $at @('pipe_listening') 6000
    $failed = LogFrom $at | Where-Object { $_ -like '*pipe_failed*' } | Select-Object -First 1
    Note 'qlite listens on the QuickLook pipe' ([bool]$line) $(if ($failed) { $failed } else { '' })
    if (-not $line) { throw 'qlite is not listening: stopping here.' }

    $sid = [Security.Principal.WindowsIdentity]::GetCurrent().User.Value
    $toggleLine = 'pipe:\\.\pipe\QuickLook.App.Pipe.{sid} QuickLook.App.PipeMessages.Toggle|{file} || "' + $testQlite + '" --toggle {file}'

    # ---- Arke (portable: a data\ folder beside arke.exe holds its settings)
    if ($Apps -in 'Both', 'Arke') {
        $adir = Join-Path $Work 'arke'
        New-Item -ItemType Directory -Force -Path (Join-Path $adir 'data') | Out-Null
        $arke = Join-Path $adir 'arke.exe'
        if (-not (Test-Path $arke)) {
            Invoke-WebRequest 'https://github.com/Koimsurai/Arke/releases/latest/download/arke.exe' -OutFile $arke -UseBasicParsing
        }
        $settings = [ordered]@{
            version                 = 2
            onboarding_done         = $true
            onboarding_offered      = $true
            external_preview        = $toggleLine
            external_preview_switch = 'QuickLook.App.PipeMessages.Switch|{file}'
        }
        $settings | ConvertTo-Json | Set-Content (Join-Path $adir 'data\settings.json') -Encoding UTF8
        $p = Start-Process $arke -ArgumentList "`"$samples`"" -PassThru
        $h = WaitWindow 'ArkeWindow'
        Note 'Arke window opens' ($h -ne [IntPtr]::Zero) "arke $((Get-Item $arke).VersionInfo.ProductVersion)"
        if ($h -ne [IntPtr]::Zero) {
            Start-Sleep -Seconds 2
            # Select a.txt through Arke's own API, then press keys in its list.
            $req = @{ v = 1; cmd = 'open'; path = $samples; select = @('a.txt') } | ConvertTo-Json -Compress
            & $arke --api $req | Out-Null
            Start-Sleep -Seconds 1
            PressAndCheck 'Arke' $h 'a.txt' 'b.txt'
        }
        Get-Process -Id $p.Id -ErrorAction SilentlyContinue | Stop-Process -Force
        Get-Process arke -ErrorAction SilentlyContinue | Where-Object { $_.Path -eq $arke } | Stop-Process -Force
        Start-Sleep -Milliseconds 500
    }

    # A preview left open by the Arke step (or a Viewer that failed to start) must not carry over.
    try {
        $c = New-Object IO.Pipes.NamedPipeClientStream('.', "QuickLook.App.Pipe.$sid", [IO.Pipes.PipeDirection]::Out)
        $c.Connect(1000); $b = [Text.Encoding]::UTF8.GetBytes("QuickLook.App.PipeMessages.Close|`r`n"); $c.Write($b, 0, $b.Length); $c.Dispose()
    } catch {}
    Start-Sleep -Milliseconds 500

    # ---- RustyFiles (portable zip; RUSTYFILES_CONFIG_DIR keeps its settings in -Work)
    if ($Apps -in 'Both', 'RustyFiles') {
        $rdir = Join-Path $Work 'rustyfiles'
        $rcfg = Join-Path $Work 'rustyfiles-config'
        New-Item -ItemType Directory -Force -Path $rdir, $rcfg | Out-Null
        $exe = Get-ChildItem $rdir -Recurse -Filter 'rustyfiles.exe' -ErrorAction SilentlyContinue | Select-Object -First 1
        if (-not $exe) {
            $rel = Invoke-RestMethod 'https://api.github.com/repos/gelenmedya/rustyfiles/releases/latest' -Headers @{ 'User-Agent' = 'qlite-test' }
            $asset = $rel.assets | Where-Object { $_.name -match 'win.*portable.*\.zip$' -and $_.name -notmatch 'arm64' } | Select-Object -First 1
            if (-not $asset) { throw "No x64 portable zip in RustyFiles $($rel.tag_name): $($rel.assets.name -join ', ')" }
            $zip = Join-Path $Work $asset.name
            Invoke-WebRequest $asset.browser_download_url -OutFile $zip -UseBasicParsing
            Expand-Archive $zip -DestinationPath $rdir -Force
            $exe = Get-ChildItem $rdir -Recurse -Filter 'rustyfiles.exe' | Select-Object -First 1
        }
        @'
space_quicklook = true
directlook_enabled = false
'@ | Set-Content (Join-Path $rcfg 'settings.toml') -Encoding UTF8
        $env:RUSTYFILES_CONFIG_DIR = $rcfg
        $before = @(Get-Process | Select-Object -ExpandProperty Id)
        $p = Start-Process $exe.FullName -ArgumentList "`"$samples`"" -PassThru
        # Its window class isn't documented: take the first visible window of a new rustyfiles process.
        $h = [IntPtr]::Zero
        $until = (Get-Date).AddSeconds(25)
        do {
            Start-Sleep -Milliseconds 400
            $proc = Get-Process | Where-Object { $_.Id -notin $before -and $_.ProcessName -like 'rustyfiles*' -and $_.MainWindowHandle -ne 0 } | Select-Object -First 1
            if ($proc) { $h = $proc.MainWindowHandle }
        } while ($h -eq [IntPtr]::Zero -and (Get-Date) -lt $until)
        Note 'RustyFiles window opens' ($h -ne [IntPtr]::Zero) "rustyfiles $($exe.VersionInfo.ProductVersion)"
        if ($h -ne [IntPtr]::Zero) {
            Start-Sleep -Seconds 2
            [Win]::Front($h) | Out-Null
            Start-Sleep -Milliseconds 300
            Key '{HOME}'   # the first item: a.txt
            PressAndCheck 'RustyFiles' $h 'a.txt' 'b.txt'
        }
        Get-Process | Where-Object { $_.Id -notin $before -and $_.ProcessName -like 'rustyfiles*' } | Stop-Process -Force -ErrorAction SilentlyContinue
        Remove-Item Env:RUSTYFILES_CONFIG_DIR
    }
} finally {
    # Stop the test copy (Helper and any Viewer it started), then bring back the user's qlite.
    Get-Process qlite -ErrorAction SilentlyContinue | Where-Object { $_.Path -eq $testQlite } | Stop-Process -Force -ErrorAction SilentlyContinue
    Start-Sleep -Milliseconds 500
    foreach ($o in $ownHelpers) {
        if ($o.ExecutablePath) {
            $rest = ArgsOf $o.CommandLine
            if ($rest -like '--helper*') { Start-Process $o.ExecutablePath -ArgumentList '--helper' } else { Start-Process $o.ExecutablePath }
        }
    }
    $report = Join-Path $Work 'REPORT.md'
    "# quicklook_apps end-to-end, $(Get-Date -Format s)`n" | Set-Content $report
    $hash = try { (Get-FileHash $Qlite -ErrorAction Stop).Hash } catch { "unreadable: $($_.Exception.Message)" }
    "qlite under test: $Qlite (sha256 $hash)`n" | Add-Content $report
    '| Check | Result | Detail |' | Add-Content $report
    '| --- | --- | --- |' | Add-Content $report
    $results | ForEach-Object { "| $($_.Check) | $($_.Result) | $($_.Detail) |" } | Add-Content $report
    Write-Host "`nReport: $report"
}
