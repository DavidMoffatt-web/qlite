<#
.SYNOPSIS
  Takes the README screenshots: every sample file in a light and a dark qlite window.

.DESCRIPTION
  Opens each file in -Samples with qlite.exe, sizes the window, waits for it to settle and saves a
  PNG of the window to -Out as <theme>-<file>.png. The windows use a settings.toml in a temporary
  folder (APPDATA and LOCALAPPDATA point there for the Viewer only), so your own settings, saved
  window place and logs are not touched. Make the samples first with
  tools/readme-shots/make_samples.py. The windows show on screen, so leave the PC alone while it runs.

.EXAMPLE
  .\readme-shots.ps1 -Samples ..\readme-shots\samples -Out ..\readme-shots\out
#>
param(
    [string]$Qlite = (Join-Path $PSScriptRoot 'qlite.exe'),
    [Parameter(Mandatory)] [string]$Samples,
    [Parameter(Mandatory)] [string]$Out,
    [string[]]$Themes = @('light', 'dark'),
    [int]$Width = 1200,
    [int]$Height = 820,
    [int]$SettleMs = 2500
)
$ErrorActionPreference = 'Stop'

Add-Type -ReferencedAssemblies System.Drawing -TypeDefinition @'
using System;
using System.Drawing;
using System.Drawing.Imaging;
using System.Runtime.InteropServices;
public static class Shot {
    [StructLayout(LayoutKind.Sequential)] public struct RECT { public int Left, Top, Right, Bottom; }
    delegate bool EnumProc(IntPtr h, IntPtr l);
    [DllImport("user32.dll")] static extern bool EnumWindows(EnumProc f, IntPtr l);
    [DllImport("user32.dll")] static extern uint GetWindowThreadProcessId(IntPtr h, out uint pid);
    [DllImport("user32.dll")] static extern bool IsWindowVisible(IntPtr h);
    [DllImport("user32.dll")] static extern IntPtr GetWindow(IntPtr h, uint cmd);
    [DllImport("user32.dll")] static extern bool SetWindowPos(IntPtr h, IntPtr after, int x, int y, int w, int cy, uint f);
    [DllImport("user32.dll")] static extern bool SetForegroundWindow(IntPtr h);
    [DllImport("user32.dll")] static extern bool PostMessage(IntPtr h, uint m, IntPtr w, IntPtr l);
    [DllImport("user32.dll")] static extern bool SetProcessDPIAware();
    [DllImport("user32.dll")] static extern void keybd_event(byte vk, byte scan, uint flags, UIntPtr extra);
    [DllImport("dwmapi.dll")] static extern int DwmGetWindowAttribute(IntPtr h, int a, out RECT r, int size);

    public static void DpiAware() { SetProcessDPIAware(); }

    public static IntPtr Find(int pid) {
        IntPtr found = IntPtr.Zero;
        EnumWindows((h, l) => {
            uint p; GetWindowThreadProcessId(h, out p);
            if (p == pid && IsWindowVisible(h) && GetWindow(h, 4) == IntPtr.Zero) { found = h; return false; }
            return true;
        }, IntPtr.Zero);
        return found;
    }

    public static void Place(IntPtr h, int w, int ht) {
        // topmost, so the screen copy sees only this window
        SetWindowPos(h, new IntPtr(-1), 80, 80, w, ht, 0x0040);
        // Windows only lets the foreground app hand focus on; a tap of Alt counts as input,
        // so the window gets focus and its title bar is drawn active.
        keybd_event(0x12, 0, 0, UIntPtr.Zero);
        keybd_event(0x12, 0, 2, UIntPtr.Zero);
        SetForegroundWindow(h);
    }

    public static void Save(IntPtr h, string path) {
        RECT r;
        // the visible frame, without the invisible resize borders
        DwmGetWindowAttribute(h, 9, out r, Marshal.SizeOf(typeof(RECT)));
        int w = r.Right - r.Left, ht = r.Bottom - r.Top;
        using (var bmp = new Bitmap(w, ht, PixelFormat.Format32bppArgb))
        using (var g = Graphics.FromImage(bmp)) {
            g.CopyFromScreen(r.Left, r.Top, 0, 0, new Size(w, ht));
            bmp.Save(path, ImageFormat.Png);
        }
    }

    public static void Close(IntPtr h) { PostMessage(h, 0x0010, IntPtr.Zero, IntPtr.Zero); }
}
'@
[Shot]::DpiAware()

$Qlite = (Resolve-Path $Qlite).Path
$files = Get-ChildItem -File (Resolve-Path $Samples)
New-Item -ItemType Directory -Force $Out | Out-Null
$Out = (Resolve-Path $Out).Path
$tmp = Join-Path $env:TEMP 'qlite-readme-shots'
$saved = @{ APPDATA = $env:APPDATA; LOCALAPPDATA = $env:LOCALAPPDATA }

try {
    foreach ($theme in $Themes) {
        $roaming = Join-Path $tmp "$theme\roaming"
        New-Item -ItemType Directory -Force (Join-Path $roaming 'qlite'), (Join-Path $tmp "$theme\local") | Out-Null
        [IO.File]::WriteAllText((Join-Path $roaming 'qlite\settings.toml'), "[view]`r`ntheme = `"$theme`"`r`n")
        $env:APPDATA = $roaming
        $env:LOCALAPPDATA = Join-Path $tmp "$theme\local"

        foreach ($f in $files) {
            # --from-helper: its own window and settings, even while a Helper runs.
            $p = Start-Process -FilePath $Qlite -ArgumentList "--from-helper `"$($f.FullName)`"" -PassThru
            $h = [IntPtr]::Zero
            $sw = [Diagnostics.Stopwatch]::StartNew()
            while ($h -eq [IntPtr]::Zero -and $sw.ElapsedMilliseconds -lt 10000) {
                Start-Sleep -Milliseconds 50
                $h = [Shot]::Find($p.Id)
            }
            if ($h -eq [IntPtr]::Zero) { Write-Warning "no window for $($f.Name)"; $p | Stop-Process -Force -ErrorAction SilentlyContinue; continue }
            [Shot]::Place($h, $Width, $Height)
            Start-Sleep -Milliseconds $SettleMs
            $png = Join-Path $Out ("$theme-" + ($f.BaseName -replace '\s+', '-').ToLower() + $f.Extension.Replace('.', '-') + '.png')
            [Shot]::Save($h, $png)
            Write-Host "saved $png"
            [Shot]::Close($h)
            if (-not $p.WaitForExit(5000)) { $p | Stop-Process -Force }
        }
    }
} finally {
    $env:APPDATA = $saved.APPDATA
    $env:LOCALAPPDATA = $saved.LOCALAPPDATA
}
