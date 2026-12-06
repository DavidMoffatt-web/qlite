# compare-quicklook.ps1: time qlite, Flick and QuickLook (QL-Win) on every file in a folder.
#
#   .\compare-quicklook.ps1 -Folder C:\my-sample-docs
#   .\compare-quicklook.ps1 -Folder C:\my-sample-docs -OnePerType -Runs 3 -Flick C:\Flick\Flick.exe
#   .\compare-quicklook.ps1 -Folder C:\my-sample-docs -Invoke Pipe -Runs 7 -Plugins Both
#
# What it measures, the same way for both apps, per file:
#   Time to preview  From the moment the preview is asked for until the preview window stops
#                    changing. The window is captured from the screen every few ms; "settled" means
#                    no visible change for -StableMs (default 1.5 s), and the time reported is the
#                    last change. Loading spinners count as changes, so a spinner is not a preview.
#   CPU time         User + kernel CPU used by the app's processes from the request until settled
#                    (plus the -StableMs quiet period), summed over all cores.
#   RAM              Highest total private bytes and working set of all the app's processes while the
#                    preview was open, sampled with the screen captures. For QuickLook that is the
#                    resident QuickLook.exe plus its children (WebView2 and so on) plus any Windows
#                    preview-handler host (prevhost.exe) it starts. For qlite it is the Viewer process
#                    plus its children, plus the idle qlite Helper (measured once, added to each row).
#
# How each app is asked to preview (-Invoke):
#   Space (default)  The real thing: an Explorer window is opened on -Folder, the file is selected
#              and Space is pressed, and Space again closes the preview. Every app's own keyboard
#              hook, Explorer lookup and resident process are in the time. All these apps hook
#              Space, so only one runs at a time: qlite (its Helper started from -QLite), then
#              PeekIt (-PeekIt) and Flick (-Flick), each skipped if not given, then QuickLook, then
#              PowerToys Peek (-Peek; Ctrl+Space, Esc to close; PowerToys itself is left running).
#              Each app previews every file (1 warm-up + -Runs) before the next app starts. The
#              time starts at the key press. RAM is every process of the app: qlite's Helper plus
#              its Viewer (and the Viewer's children), PeekIt plus its WebView2 processes,
#              Flick.exe, QuickLook.exe plus its helpers. qlite keeps a closed Viewer hidden for
#              5 s and reuses it, and the runs here come well inside 5 s of each other, so qlite's
#              numbers are those of someone flicking through files.
#   Pipe       The older method, qlite and QuickLook only: qlite.exe <file> starts a fresh Viewer
#              per preview (no Helper, no lookup), and QuickLook gets its "Invoke" message straight
#              on its named pipe. Runs alternate between the two apps per file.
#
# One discarded warm-up run per file and app (so every app reads the file from the OS cache);
# medians are reported. -OnePerType keeps one file per extension (the "-medium" one if there is
# one, else the middle one by size), which cuts a 127-file folder to about 37 files.
#
# -Plugins controls the QuickLook runs: AsInstalled (your QuickLook as it is), Off (your user plugins
# moved aside for the run and put back after, even on Ctrl+C), or Both (default). Plugins built into
# QuickLook stay on in every mode.
#
# Output goes to a new folder (-Out, default .\compare-<date>\):
#   runs.csv      one row per measured run (raw data)
#   summary.csv   medians per file and app
#   summary.md    the same as a markdown table
#   system.txt    Windows, CPU, RAM, disk, app versions, QuickLook plugins
#   shots\        the settled preview of each file in each app, and report.html showing them side by
#                 side. Check it: a "preview" that is only a file-info card is not a real preview.
#
# Windows pop up and are closed again while it runs; leave the mouse and keyboard alone. With
# -Invoke Space the script stops every qlite.exe, Flick.exe and QuickLook.exe of your session first
# and starts your qlite Helper and QuickLook again at the end.
# Nothing is installed and no files are changed, except the plugin folder rename for -Plugins Off.

param(
  [Parameter(Mandatory = $true)][string]$Folder,
  [int]$Runs = 5,
  [ValidateSet("AsInstalled", "Off", "Both")][string]$Plugins = "Both",
  [string]$QLite = "",
  [string]$QuickLook = "",
  [string]$Flick = "",
  [string]$PeekIt = "",
  [switch]$Peek,
  [ValidateSet("Space", "Pipe")][string]$Invoke = "Space",
  [switch]$OnePerType,
  [string]$Out = "",
  [int]$StableMs = 1500,
  [int]$PauseMs = 400,
  [int]$TimeoutMs = 20000,
  [switch]$Recurse,
  [switch]$SkipQLite,
  [switch]$SkipQuickLook
)
$SkipFlick = -not $Flick
$SkipPeekIt = -not $PeekIt
$ErrorActionPreference = "Stop"
$here = Split-Path -Parent $MyInvocation.MyCommand.Path

# ------------------------------------------------------------------------------------------------
# Native measuring code: launching, screen capture, process tree sampling. C# 5 so that Windows
# PowerShell 5.1 can compile it.
# ------------------------------------------------------------------------------------------------
Add-Type -ReferencedAssemblies System.Drawing -TypeDefinition @'
using System;
using System.Collections.Generic;
using System.Diagnostics;
using System.Drawing;
using System.Drawing.Imaging;
using System.IO;
using System.IO.Pipes;
using System.Runtime.InteropServices;
using System.Text;
using System.Threading;

public class QlbResult {
    public bool Shown;
    public bool Settled;
    public double WindowMs = -1;
    public double PreviewMs = -1;
    public double CpuMs;
    public double PeakPrivateMB;
    public double PeakWorkingSetMB;
    public double BasePrivateMB;
    public double BaseWorkingSetMB;
    public int Width;
    public int Height;
    public int Changes;
    public int BlankFrames;
    public int Frames;
    public string Processes = "";
    public IntPtr Hwnd;
    public int LaunchedPid;
}

public static class Qlb {
    [StructLayout(LayoutKind.Sequential, CharSet = CharSet.Unicode)]
    struct PROCESSENTRY32W {
        public uint dwSize; public uint cntUsage; public uint th32ProcessID; public IntPtr th32DefaultHeapID;
        public uint th32ModuleID; public uint cntThreads; public uint th32ParentProcessID; public int pcPriClassBase;
        public uint dwFlags; [MarshalAs(UnmanagedType.ByValTStr, SizeConst = 260)] public string szExeFile;
    }
    [StructLayout(LayoutKind.Sequential)]
    struct PMC_EX {
        public uint cb; public uint PageFaultCount; public UIntPtr PeakWorkingSetSize; public UIntPtr WorkingSetSize;
        public UIntPtr QuotaPeakPagedPoolUsage; public UIntPtr QuotaPagedPoolUsage; public UIntPtr QuotaPeakNonPagedPoolUsage;
        public UIntPtr QuotaNonPagedPoolUsage; public UIntPtr PagefileUsage; public UIntPtr PeakPagefileUsage; public UIntPtr PrivateUsage;
    }
    [StructLayout(LayoutKind.Sequential)] public struct RECT { public int Left, Top, Right, Bottom; }
    delegate bool EnumProc(IntPtr h, IntPtr l);

    [DllImport("kernel32.dll", SetLastError = true)] static extern IntPtr CreateToolhelp32Snapshot(uint f, uint pid);
    [DllImport("kernel32.dll", CharSet = CharSet.Unicode)] static extern bool Process32FirstW(IntPtr s, ref PROCESSENTRY32W e);
    [DllImport("kernel32.dll", CharSet = CharSet.Unicode)] static extern bool Process32NextW(IntPtr s, ref PROCESSENTRY32W e);
    [DllImport("kernel32.dll")] static extern bool CloseHandle(IntPtr h);
    [DllImport("kernel32.dll")] static extern IntPtr OpenProcess(uint access, bool inherit, uint pid);
    [DllImport("kernel32.dll")] static extern bool GetProcessTimes(IntPtr h, out long c, out long e, out long k, out long u);
    [DllImport("kernel32.dll")] static extern uint GetProcessId(IntPtr h);
    [DllImport("psapi.dll")] static extern bool GetProcessMemoryInfo(IntPtr h, out PMC_EX c, uint cb);
    [DllImport("user32.dll")] static extern bool EnumWindows(EnumProc cb, IntPtr l);
    [DllImport("user32.dll")] static extern uint GetWindowThreadProcessId(IntPtr h, out uint pid);
    [DllImport("user32.dll")] static extern bool IsWindowVisible(IntPtr h);
    [DllImport("user32.dll")] static extern bool IsWindow(IntPtr h);
    [DllImport("user32.dll")] static extern bool IsIconic(IntPtr h);
    [DllImport("user32.dll")] static extern bool GetWindowRect(IntPtr h, out RECT r);
    [DllImport("user32.dll")] static extern int GetSystemMetrics(int i);
    [DllImport("user32.dll")] static extern bool SetWindowPos(IntPtr h, IntPtr after, int x, int y, int cx, int cy, uint f);
    [DllImport("user32.dll")] static extern bool PostMessage(IntPtr h, uint msg, IntPtr w, IntPtr l);
    [DllImport("user32.dll")] static extern IntPtr SetProcessDpiAwarenessContext(IntPtr c);
    [DllImport("dwmapi.dll")] static extern int DwmGetWindowAttribute(IntPtr h, int attr, out RECT r, int size);
    [DllImport("dwmapi.dll")] static extern int DwmGetWindowAttribute(IntPtr h, int attr, out int v, int size);

    // ---- keyboard and Explorer focus (for -Invoke Space) ----------------------------------------
    [DllImport("user32.dll")] static extern void keybd_event(byte vk, byte scan, uint flags, UIntPtr extra);
    public static void Tap(byte vk, byte scan) {
        keybd_event(vk, scan, 0, UIntPtr.Zero);
        keybd_event(vk, scan, 2u, UIntPtr.Zero);
    }
    // The key that opens a preview: Space, or Ctrl+Space for PowerToys Peek.
    public static bool CtrlSpace;
    public static void PressPreviewKey() {
        if (CtrlSpace) keybd_event(0x11, 0x1D, 0, UIntPtr.Zero);
        Tap(0x20, 0x39);
        if (CtrlSpace) keybd_event(0x11, 0x1D, 2u, UIntPtr.Zero);
    }
    [DllImport("user32.dll")] public static extern IntPtr GetForegroundWindow();
    [DllImport("user32.dll")] static extern bool SetForegroundWindow(IntPtr h);
    [DllImport("user32.dll")] static extern bool BringWindowToTop(IntPtr h);
    [DllImport("user32.dll")] static extern bool ShowWindow(IntPtr h, int cmd);
    [DllImport("user32.dll")] static extern IntPtr SetFocus(IntPtr h);
    [DllImport("user32.dll")] static extern uint GetWindowThreadProcessId(IntPtr h, IntPtr pid);
    [DllImport("user32.dll")] static extern bool AttachThreadInput(uint a, uint b, bool attach);
    [DllImport("kernel32.dll")] static extern uint GetCurrentThreadId();
    [DllImport("user32.dll")] static extern bool EnumChildWindows(IntPtr parent, EnumProc f, IntPtr l);
    [DllImport("user32.dll", CharSet = CharSet.Unicode)] static extern IntPtr FindWindow(string cls, string title);
    static string Cls(IntPtr h) { var sb = new StringBuilder(256); GetClassName(h, sb, 256); return sb.ToString(); }
    public static bool WindowClassExists(string cls) { return FindWindow(cls, null) != IntPtr.Zero; }

    // The items view of the visible tab: DirectUIHWND inside SHELLDLL_DefView.
    static IntPtr FindItems(IntPtr top) {
        IntPtr found = IntPtr.Zero;
        EnumChildWindows(top, delegate (IntPtr h, IntPtr l) {
            if (Cls(h) == "SHELLDLL_DefView" && IsWindowVisible(h)) {
                EnumChildWindows(h, delegate (IntPtr c, IntPtr l2) {
                    if (Cls(c) == "DirectUIHWND") { found = c; return false; }
                    return true;
                }, IntPtr.Zero);
                if (found != IntPtr.Zero) return false;
            }
            return true;
        }, IntPtr.Zero);
        return found;
    }

    // Bring a window to the front (Explorer: and put the keyboard focus in its items view).
    public static bool Front(IntPtr top, bool focusItems) {
        if (IsIconic(top)) ShowWindow(top, 9);
        uint me = GetCurrentThreadId();
        uint fg = GetWindowThreadProcessId(GetForegroundWindow(), IntPtr.Zero);
        uint target = GetWindowThreadProcessId(top, IntPtr.Zero);
        if (fg != 0 && fg != me) AttachThreadInput(me, fg, true);
        if (target != me && target != fg) AttachThreadInput(me, target, true);
        BringWindowToTop(top);
        SetForegroundWindow(top);
        if (focusItems) { IntPtr items = FindItems(top); if (items != IntPtr.Zero) SetFocus(items); }
        if (target != me && target != fg) AttachThreadInput(me, target, false);
        if (fg != 0 && fg != me) AttachThreadInput(me, fg, false);
        return GetForegroundWindow() == top;
    }

    const uint QUERY = 0x1000; // PROCESS_QUERY_LIMITED_INFORMATION
    const uint SYNCHRONIZE = 0x00100000;

    static Qlb() {
        try { SetProcessDpiAwarenessContext(new IntPtr(-4)); } catch { }
    }

    // ---- process tree ---------------------------------------------------------------------
    public class ProcInfo { public uint Pid; public uint Parent; public string Name; }

    public static List<ProcInfo> Snapshot() {
        var list = new List<ProcInfo>();
        IntPtr s = CreateToolhelp32Snapshot(2, 0);
        if (s == new IntPtr(-1)) return list;
        var e = new PROCESSENTRY32W(); e.dwSize = (uint)Marshal.SizeOf(typeof(PROCESSENTRY32W));
        if (Process32FirstW(s, ref e)) {
            do { var p = new ProcInfo(); p.Pid = e.th32ProcessID; p.Parent = e.th32ParentProcessID; p.Name = e.szExeFile; list.Add(p); }
            while (Process32NextW(s, ref e));
        }
        CloseHandle(s);
        return list;
    }

    // New = started during this preview. For those the process's own peak counters are used, so a
    // short spike between two samples (a decode helper, say) is not missed.
    // Resident = a helper (Word, Excel...) that was already running when the preview started: it
    // counts with its CPU delta and its memory growth during the preview.
    class Tracked { public uint Pid; public string Name; public IntPtr H; public long CpuStart; public long CpuLast; public bool New; public double OwnPeakPriv, OwnPeakWs; public bool Resident; public double StartPriv, StartWs; }

    class Tracker {
        public Dictionary<uint, Tracked> Procs = new Dictionary<uint, Tracked>();
        public HashSet<uint> Roots = new HashSet<uint>();
        public HashSet<uint> Exclude = new HashSet<uint>();
        public HashSet<uint> Baseline = new HashSet<uint>();
        public string[] ExtraNames = new string[0];     // count if started during the preview
        public string[] ResidentNames = new string[0];  // also count if already running (growth only)
        public double PeakPriv, PeakWs;

        static bool NameIn(string n, string[] list) {
            foreach (var s in list) if (string.Equals(n, s, StringComparison.OrdinalIgnoreCase)) return true;
            return false;
        }

        public void Add(uint pid, string name, bool existedBefore) {
            if (Procs.ContainsKey(pid) || Exclude.Contains(pid)) return;
            IntPtr h = OpenProcess(QUERY | SYNCHRONIZE, false, pid);
            if (h == IntPtr.Zero) return;
            var t = new Tracked(); t.Pid = pid; t.Name = name; t.H = h;
            long c, x, k, u;
            t.CpuStart = (existedBefore && GetProcessTimes(h, out c, out x, out k, out u)) ? k + u : 0;
            t.CpuLast = t.CpuStart;
            t.New = !existedBefore;
            Procs[pid] = t;
        }

        public void Refresh(bool initial) {
            var snap = Snapshot();
            var kids = new Dictionary<uint, List<ProcInfo>>();
            foreach (var p in snap) {
                List<ProcInfo> l;
                if (!kids.TryGetValue(p.Parent, out l)) { l = new List<ProcInfo>(); kids[p.Parent] = l; }
                l.Add(p);
                if (initial) Baseline.Add(p.Pid);
            }
            var stack = new Stack<uint>();
            foreach (var r in Roots) {
                foreach (var p in snap) if (p.Pid == r) Add(p.Pid, p.Name, initial);
                stack.Push(r);
            }
            // children of every tracked process, so a child whose parent already exited stays found
            foreach (var pid in new List<uint>(Procs.Keys)) stack.Push(pid);
            var seen = new HashSet<uint>();
            while (stack.Count > 0) {
                uint pid = stack.Pop();
                if (!seen.Add(pid)) continue;
                List<ProcInfo> l;
                if (!kids.TryGetValue(pid, out l)) continue;
                foreach (var c in l) { Add(c.Pid, c.Name, initial); stack.Push(c.Pid); }
            }
            // Helpers the app reaches through COM/DCOM (Office preview handlers run inside Word,
            // Excel and PowerPoint started by Windows, not by the app). A process with a visible
            // window is someone's own document and is never counted.
            foreach (var p in snap) {
                if (Procs.ContainsKey(p.Pid) || Exclude.Contains(p.Pid)) continue;
                bool resident = Baseline.Contains(p.Pid);
                if (resident ? !(initial && NameIn(p.Name, ResidentNames)) : (initial || !(NameIn(p.Name, ExtraNames) || NameIn(p.Name, ResidentNames)))) continue;
                if (HasVisibleWindow(p.Pid)) { Exclude.Add(p.Pid); continue; }
                Add(p.Pid, p.Name, resident);
                Tracked t;
                if (resident && Procs.TryGetValue(p.Pid, out t)) {
                    t.Resident = true;
                    PMC_EX m;
                    if (GetProcessMemoryInfo(t.H, out m, (uint)Marshal.SizeOf(typeof(PMC_EX)))) {
                        t.StartPriv = (double)m.PrivateUsage.ToUInt64() / 1048576.0;
                        t.StartWs = (double)m.WorkingSetSize.ToUInt64() / 1048576.0;
                    }
                }
            }
        }

        // Returns (private, ws) totals, updates CPU and peaks. Processes that were already running
        // count with their current memory; processes started for this preview count with their own
        // peak so far (kept after they exit), which is never lower than what sampling would see.
        public void Sample(out double priv, out double ws) {
            priv = 0; ws = 0;
            foreach (var t in Procs.Values) {
                long c, x, k, u;
                bool gotTimes = GetProcessTimes(t.H, out c, out x, out k, out u);
                if (gotTimes) t.CpuLast = k + u;
                bool exited = gotTimes && x != 0;
                PMC_EX m;
                // (an exited process's peaks are still readable through the open handle, if Windows
                // keeps them; Math.Max below ignores it when it does not)
                if ((!exited || t.New) && GetProcessMemoryInfo(t.H, out m, (uint)Marshal.SizeOf(typeof(PMC_EX)))) {
                    if (t.New) {
                        t.OwnPeakPriv = Math.Max(t.OwnPeakPriv, (double)m.PeakPagefileUsage.ToUInt64() / 1048576.0);
                        t.OwnPeakWs = Math.Max(t.OwnPeakWs, (double)m.PeakWorkingSetSize.ToUInt64() / 1048576.0);
                    } else if (t.Resident) {
                        priv += Math.Max(0, (double)m.PrivateUsage.ToUInt64() / 1048576.0 - t.StartPriv);
                        ws += Math.Max(0, (double)m.WorkingSetSize.ToUInt64() / 1048576.0 - t.StartWs);
                    } else {
                        priv += (double)m.PrivateUsage.ToUInt64() / 1048576.0;
                        ws += (double)m.WorkingSetSize.ToUInt64() / 1048576.0;
                    }
                }
                if (t.New) { priv += t.OwnPeakPriv; ws += t.OwnPeakWs; }
            }
            if (priv > PeakPriv) PeakPriv = priv;
            if (ws > PeakWs) PeakWs = ws;
        }

        public double CpuMs() {
            long sum = 0;
            foreach (var t in Procs.Values) sum += t.CpuLast - t.CpuStart;
            return sum / 10000.0;
        }

        // Processes whose windows can be the preview: the app's own tree, not the Office or
        // preview-handler helpers it uses (a hidden Word can put up a dialog of its own).
        public HashSet<uint> WindowOwners() {
            var set = new HashSet<uint>();
            foreach (var t in Procs.Values)
                if (!NameIn(t.Name, ExtraNames) && !NameIn(t.Name, ResidentNames)) set.Add(t.Pid);
            return set;
        }

        public string Names() {
            var sb = new StringBuilder();
            foreach (var t in Procs.Values) { if (sb.Length > 0) sb.Append(' '); sb.Append(t.Name); }
            return sb.ToString();
        }

        public void Close() { foreach (var t in Procs.Values) CloseHandle(t.H); }
    }

    // ---- windows ----------------------------------------------------------------------------
    static RECT Bounds(IntPtr h) {
        RECT r;
        if (DwmGetWindowAttribute(h, 9, out r, Marshal.SizeOf(typeof(RECT))) != 0) GetWindowRect(h, out r);
        return r;
    }

    public static IntPtr FindPreviewWindow(uint pid) {
        var one = new HashSet<uint>(); one.Add(pid);
        return FindPreviewWindow(one);
    }
    public static IntPtr FindPreviewWindow(HashSet<uint> pids) {
        IntPtr best = IntPtr.Zero; long bestArea = 0;
        int vx = GetSystemMetrics(76), vy = GetSystemMetrics(77), vw = GetSystemMetrics(78), vh = GetSystemMetrics(79);
        EnumWindows(delegate (IntPtr h, IntPtr l) {
            uint wp; GetWindowThreadProcessId(h, out wp);
            if (!pids.Contains(wp) || !IsWindowVisible(h) || IsIconic(h)) return true;
            int cloaked; if (DwmGetWindowAttribute(h, 14, out cloaked, 4) == 0 && cloaked != 0) return true;
            RECT r = Bounds(h);
            int w = r.Right - r.Left, ht = r.Bottom - r.Top;
            if (w < 150 || ht < 100) return true;
            if (r.Right <= vx || r.Bottom <= vy || r.Left >= vx + vw || r.Top >= vy + vh) return true;
            long a = (long)w * ht;
            if (a > bestArea) { bestArea = a; best = h; }
            return true;
        }, IntPtr.Zero);
        return best;
    }

    // A visible Word/Excel/PowerPoint/Outlook document window: someone's own work. Dialogs (a
    // preview-handler Word can show "proofing tools missing" and similar) do not count.
    [DllImport("user32.dll", CharSet = CharSet.Unicode)] static extern int GetClassName(IntPtr h, StringBuilder s, int n);
    static readonly string[] MainFrames = { "OpusApp", "XLMAIN", "PPTFrameClass", "rctrl_renwnd32" };
    public static bool HasVisibleWindow(uint pid) {
        bool found = false;
        EnumWindows(delegate (IntPtr h, IntPtr l) {
            uint wp; GetWindowThreadProcessId(h, out wp);
            if (wp != pid || !IsWindowVisible(h)) return true;
            var cls = new StringBuilder(64); GetClassName(h, cls, 64);
            if (Array.IndexOf(MainFrames, cls.ToString()) >= 0) { found = true; return false; }
            return true;
        }, IntPtr.Zero);
        return found;
    }

    // Hidden, destroyed or cloaked (Flick hides its preview by cloaking it).
    public static bool WindowGone(IntPtr h) {
        if (!IsWindow(h) || !IsWindowVisible(h)) return true;
        int cloaked; return DwmGetWindowAttribute(h, 14, out cloaked, 4) == 0 && cloaked != 0;
    }
    public static void CloseWindow(IntPtr h) { PostMessage(h, 0x0010, IntPtr.Zero, IntPtr.Zero); }

    // ---- QuickLook pipe -----------------------------------------------------------------------
    public static string PipeName() {
        return "QuickLook.App.Pipe." + System.Security.Principal.WindowsIdentity.GetCurrent().User.Value;
    }
    public static bool PipeSend(string message, string path, int timeoutMs) {
        try {
            using (var c = new NamedPipeClientStream(".", PipeName(), PipeDirection.Out)) {
                c.Connect(timeoutMs);
                using (var w = new StreamWriter(c)) { w.WriteLine(message + "|" + (path ?? "") + "|"); w.Flush(); }
            }
            return true;
        } catch { return false; }
    }

    // ---- one measured preview -----------------------------------------------------------------
    // space: press Space now (the caller has selected <file> in Explorer and brought it to the
    //        front); the preview window may belong to any process of the roots' trees.
    // qliteExe != null: start "qliteExe <file>" and follow that process.
    // otherwise: send QuickLook's Invoke message for <file>; QuickLook.exe (roots[0]) owns the window.
    public static QlbResult Measure(string qliteExe, string file, uint[] roots, string[] extraNames,
                                    string[] residentNames, int timeoutMs, int stableMs, string pngPath, bool space) {
        var res = new QlbResult();
        var tr = new Tracker();
        tr.ExtraNames = extraNames ?? new string[0];
        tr.ResidentNames = residentNames ?? new string[0];
        // PowerShell passes $null to a string parameter as "", so test for empty, not null.
        if (string.IsNullOrEmpty(qliteExe)) qliteExe = null;
        if (string.IsNullOrEmpty(pngPath)) pngPath = null;
        if (space) qliteExe = null;
        if (qliteExe == null && roots != null) foreach (var rootPid in roots) tr.Roots.Add(rootPid);
        tr.Refresh(true);
        double bp, bw; tr.Sample(out bp, out bw);
        res.BasePrivateMB = bp; res.BaseWorkingSetMB = bw;
        tr.PeakPriv = 0; tr.PeakWs = 0;

        uint windowPid = (roots != null && roots.Length > 0) ? roots[0] : 0;
        var sw = Stopwatch.StartNew();
        if (space) {
            PressPreviewKey();
        } else if (qliteExe != null) {
            var psi = new ProcessStartInfo(qliteExe, "\"" + file + "\"");
            psi.UseShellExecute = false;
            var p = Process.Start(psi);
            windowPid = (uint)p.Id;
            res.LaunchedPid = p.Id;
            tr.Roots.Add(windowPid);
        } else {
            PipeSend("QuickLook.App.PipeMessages.Invoke", file, 5000);
        }

        IntPtr hwnd = IntPtr.Zero;
        Bitmap bmp = null; Graphics g = null;
        int[] prev = null; int prevW = 0, prevH = 0;
        double lastChange = -1;
        bool lastBlank = true;
        int sampleEvery = 0;
        while (true) {
            double now = sw.Elapsed.TotalMilliseconds;
            if (sampleEvery++ % 3 == 0) tr.Refresh(false);
            double p0, w0; tr.Sample(out p0, out w0);

            if (hwnd == IntPtr.Zero || WindowGone(hwnd)) {
                hwnd = space ? FindPreviewWindow(tr.WindowOwners()) : FindPreviewWindow(windowPid);
                if (hwnd != IntPtr.Zero) {
                    if (res.WindowMs < 0) res.WindowMs = now;
                    // keep it above other windows so the screen capture sees only the preview
                    SetWindowPos(hwnd, new IntPtr(-1), 0, 0, 0, 0, 0x0001 | 0x0002 | 0x0010);
                }
            }
            if (hwnd != IntPtr.Zero) {
                RECT r = Bounds(hwnd);
                int w = Math.Max(1, r.Right - r.Left), h = Math.Max(1, r.Bottom - r.Top);
                if (bmp == null || bmp.Width != w || bmp.Height != h) {
                    if (g != null) g.Dispose(); if (bmp != null) bmp.Dispose();
                    bmp = new Bitmap(w, h, PixelFormat.Format32bppArgb); g = Graphics.FromImage(bmp);
                }
                bool ok = true;
                try { g.CopyFromScreen(r.Left, r.Top, 0, 0, new Size(w, h)); } catch { ok = false; }
                if (ok) {
                    res.Frames++;
                    int[] cur = Grid(bmp);
                    // A window of one flat colour is not a preview yet: never settle on it.
                    lastBlank = Distinct(cur, (w + 3) / 4, (h + 3) / 4, 4) < 4;
                    if (lastBlank) res.BlankFrames++;
                    bool changed = prev == null || w != prevW || h != prevH || Diff(prev, cur) > 8;
                    if (changed && !lastBlank) { lastChange = sw.Elapsed.TotalMilliseconds; res.Changes++; }
                    prev = cur; prevW = w; prevH = h;
                    res.Width = w; res.Height = h;
                }
            }
            now = sw.Elapsed.TotalMilliseconds;
            if (lastChange >= 0 && !lastBlank && now - lastChange >= stableMs) { res.Settled = true; break; }
            if (now >= timeoutMs) break;
            Thread.Sleep(1);
        }
        res.Shown = hwnd != IntPtr.Zero;
        res.PreviewMs = lastChange;
        tr.Refresh(false);
        double pf, wf; tr.Sample(out pf, out wf);
        res.CpuMs = tr.CpuMs();
        res.PeakPrivateMB = tr.PeakPriv;
        res.PeakWorkingSetMB = tr.PeakWs;
        res.Processes = tr.Names();
        res.Hwnd = hwnd;
        if (bmp != null && pngPath != null) { try { bmp.Save(pngPath, ImageFormat.Png); } catch { } }
        if (g != null) g.Dispose(); if (bmp != null) bmp.Dispose();
        tr.Close();
        return res;
    }

    // Every 4th pixel in each direction; small enough to compare in well under a millisecond.
    static int[] Grid(Bitmap b) {
        var d = b.LockBits(new Rectangle(0, 0, b.Width, b.Height), ImageLockMode.ReadOnly, PixelFormat.Format32bppArgb);
        int cols = (b.Width + 3) / 4, rows = (b.Height + 3) / 4;
        var outp = new int[cols * rows];
        var row = new int[b.Width];
        for (int y = 0, i = 0; y < b.Height; y += 4) {
            Marshal.Copy(new IntPtr(d.Scan0.ToInt64() + (long)y * d.Stride), row, 0, b.Width);
            for (int x = 0; x < b.Width; x += 4) outp[i++] = row[x];
        }
        b.UnlockBits(d);
        return outp;
    }
    // Number of sampled pixels that differ; a blinking caret changes only a handful.
    // Distinct sampled colours inside the window (edges skipped, so a lone scrollbar or title
    // bar does not count as content), stopping once "enough" are seen.
    static int Distinct(int[] a, int cols, int rows, int enough) {
        var seen = new HashSet<int>();
        int x0 = cols * 6 / 100, x1 = cols * 94 / 100, y0 = rows * 8 / 100, y1 = rows * 96 / 100;
        for (int y = y0; y < y1; y++)
            for (int x = x0; x < x1; x++)
                if (seen.Add(a[y * cols + x]) && seen.Count >= enough) return seen.Count;
        return seen.Count;
    }
    static int Diff(int[] a, int[] b) {
        int n = 0;
        for (int i = 0; i < a.Length; i++) if (a[i] != b[i]) n++;
        return n;
    }

    public static double ProcessCpuMs(int pid) {
        IntPtr h = OpenProcess(QUERY, false, (uint)pid);
        if (h == IntPtr.Zero) return -1;
        long c, x, k, u; GetProcessTimes(h, out c, out x, out k, out u);
        CloseHandle(h);
        return (k + u) / 10000.0;
    }
}
'@

# ------------------------------------------------------------------------------------------------
# Setup
# ------------------------------------------------------------------------------------------------
$Folder = (Resolve-Path -LiteralPath $Folder).Path
$files = @(Get-ChildItem -LiteralPath $Folder -File -Recurse:$Recurse |
  Where-Object { -not ($_.Attributes -band [IO.FileAttributes]::Hidden) } | Sort-Object FullName)
if (-not $files.Count) { throw "No files in $Folder" }
if ($OnePerType) {
  $files = @($files | Group-Object { $_.Extension.ToLower() } | ForEach-Object {
      $g = @($_.Group | Sort-Object Length)
      $m = @($g | Where-Object { $_.BaseName -match '-medium$' } | Select-Object -First 1)
      if ($m.Count) { $m[0] } else { $g[[int][math]::Floor(($g.Count - 1) / 2)] }
    } | Sort-Object FullName)
  Write-Host "One file per type: $($files.Count) files."
}
if ($Invoke -eq "Space" -and $Recurse) { throw "-Recurse needs -Invoke Pipe (Space previews the files of one Explorer folder)" }
if ($Invoke -eq "Pipe" -and -not $SkipFlick) { Write-Host "Flick has no pipe to ask it for a preview: -Invoke Pipe skips it."; $SkipFlick = $true }
if (-not $SkipFlick) { $Flick = (Resolve-Path -LiteralPath $Flick).Path }
if ($Invoke -eq "Pipe" -and -not $SkipPeekIt) { Write-Host "PeekIt has no pipe to ask it for a preview: -Invoke Pipe skips it."; $SkipPeekIt = $true }
if (-not $SkipPeekIt) { $PeekIt = (Resolve-Path -LiteralPath $PeekIt).Path }
# PowerToys Peek: PowerToys must be installed with Peek turned on and its shortcut left at Ctrl+Space.
$PeekUi = $null; $PowerToys = $null
if ($Peek) {
  if ($Invoke -eq "Pipe") { throw "-Peek needs -Invoke Space" }
  $ptRun = Get-Process PowerToys -ErrorAction SilentlyContinue | Select-Object -First 1
  $PowerToys = if ($ptRun -and $ptRun.Path) { $ptRun.Path } else {
    @((Join-Path $env:LOCALAPPDATA "PowerToys\PowerToys.exe"), (Join-Path $env:ProgramFiles "PowerToys\PowerToys.exe")) |
      Where-Object { Test-Path -LiteralPath $_ } | Select-Object -First 1 }
  if (-not $PowerToys) { throw "PowerToys not found (install it, or leave out -Peek)" }
  $PeekUi = Join-Path (Split-Path -Parent $PowerToys) "WinUI3Apps\PowerToys.Peek.UI.exe"
  if (-not (Test-Path -LiteralPath $PeekUi)) { throw "Peek not found at $PeekUi" }
}

if (-not $QLite) { $QLite = Join-Path $here "qlite.exe" }
if (-not $SkipQLite -and -not (Test-Path -LiteralPath $QLite)) { throw "qlite.exe not found at $QLite (pass -QLite)" }

function Find-QuickLook {
  $running = Get-Process QuickLook -ErrorAction SilentlyContinue | Select-Object -First 1
  if ($running -and $running.Path) { return $running.Path }
  $candidates = @(
    (Join-Path $env:LOCALAPPDATA "Programs\QuickLook\QuickLook.exe"),
    (Join-Path $env:ProgramFiles "QuickLook\QuickLook.exe"),
    (Join-Path ${env:ProgramFiles(x86)} "QuickLook\QuickLook.exe")
  )
  foreach ($c in $candidates) { if ($c -and (Test-Path -LiteralPath $c)) { return $c } }
  $appx = Get-AppxPackage -Name "*QuickLook*" -ErrorAction SilentlyContinue | Select-Object -First 1
  if ($appx) { $p = Join-Path $appx.InstallLocation "QuickLook.exe"; if (Test-Path -LiteralPath $p) { return $p } }
  return $null
}
if (-not $SkipQuickLook) {
  if (-not $QuickLook) { $QuickLook = Find-QuickLook }
  if (-not $QuickLook -or -not (Test-Path -LiteralPath $QuickLook)) { throw "QuickLook.exe not found (pass -QuickLook, or -SkipQuickLook)" }
}

if (-not $Out) { $Out = Join-Path (Get-Location) ("compare-" + (Get-Date -Format "yyyyMMdd-HHmm")) }
New-Item -ItemType Directory -Force -Path $Out, (Join-Path $Out "shots") | Out-Null
$runsCsv = Join-Path $Out "runs.csv"

# QuickLook keeps user plugins and settings next to the exe in portable mode, otherwise in AppData.
$qlData = $null; $qlPluginDir = $null; $qlPluginsOff = $null
if (-not $SkipQuickLook) {
  $qlDir = Split-Path -Parent $QuickLook
  $qlData = if (Test-Path -LiteralPath (Join-Path $qlDir "portable.lock")) { Join-Path $qlDir "UserData" } else { Join-Path $env:APPDATA "pooi.moe\QuickLook" }
  $qlPluginDir = Join-Path $qlData "QuickLook.Plugin"
  $qlPluginsOff = Join-Path $qlData "QuickLook.Plugin.compare-off"
  # A previous run that was killed hard may have left the plugins moved aside.
  if ((Test-Path -LiteralPath $qlPluginsOff) -and -not (Test-Path -LiteralPath $qlPluginDir)) {
    Rename-Item -LiteralPath $qlPluginsOff -NewName "QuickLook.Plugin"
    Write-Host "Put back QuickLook plugins left aside by an earlier run."
  }
}

function Stop-QuickLook {
  $p = Get-Process QuickLook -ErrorAction SilentlyContinue
  if (-not $p) { return }
  [Qlb]::PipeSend("QuickLook.App.PipeMessages.Quit", "", 2000) | Out-Null
  $p | ForEach-Object { if (-not $_.WaitForExit(8000)) { Stop-Process -Id $_.Id -Force } }
  Start-Sleep -Milliseconds 500
}
function Start-QuickLook {
  Start-Process -FilePath $QuickLook | Out-Null
  $deadline = (Get-Date).AddSeconds(30)
  while ((Get-Date) -lt $deadline) {
    $p = Get-Process QuickLook -ErrorAction SilentlyContinue | Select-Object -First 1
    $pipeUp = try { [IO.Directory]::GetFiles("\\.\pipe\") -contains ("\\.\pipe\" + [Qlb]::PipeName()) } catch { $false }
    if ($p -and $pipeUp) {
      Start-Sleep -Seconds 3   # let start-up work finish before the first preview
      return $p
    }
    Start-Sleep -Milliseconds 200
  }
  throw "QuickLook did not start"
}
function Close-QuickLookPreview($hwnd) {
  [Qlb]::PipeSend("QuickLook.App.PipeMessages.Close", "", 2000) | Out-Null
  $t = [Diagnostics.Stopwatch]::StartNew()
  while ($hwnd -ne [IntPtr]::Zero -and -not [Qlb]::WindowGone($hwnd) -and $t.ElapsedMilliseconds -lt 3000) { Start-Sleep -Milliseconds 50 }
}
function Close-QLite($res) {
  if ($res.Hwnd -ne [IntPtr]::Zero) { [Qlb]::CloseWindow($res.Hwnd) }
  $p = Get-Process -Id $res.LaunchedPid -ErrorAction SilentlyContinue
  if ($p -and -not $p.WaitForExit(3000)) { Stop-Process -Id $p.Id -Force -ErrorAction SilentlyContinue }
}

# ------------------------------------------------------------------------------------------------
# System info
# ------------------------------------------------------------------------------------------------
$os  = Get-CimInstance Win32_OperatingSystem
$cpu = Get-CimInstance Win32_Processor | Select-Object -First 1
$ramGB = [math]::Round((Get-CimInstance Win32_ComputerSystem).TotalPhysicalMemory / 1GB, 1)
$drive = (Split-Path -Qualifier $Folder).TrimEnd(':')
$disk = try { Get-Partition -DriveLetter $drive | Get-Disk | Get-PhysicalDisk | Select-Object -First 1 } catch { $null }
$qliteVer = if (-not $SkipQLite) { (Get-Item -LiteralPath $QLite).VersionInfo.FileVersion } else { "" }
$qlVer = if (-not $SkipQuickLook) { (Get-Item -LiteralPath $QuickLook).VersionInfo.ProductVersion } else { "" }
$qlPluginList = if ($qlPluginDir -and (Test-Path -LiteralPath $qlPluginDir)) {
  @(Get-ChildItem -LiteralPath $qlPluginDir -Directory | ForEach-Object { $_.Name })
} else { @() }
$sys = @(
  "Date:       $(Get-Date -Format 'yyyy-MM-dd HH:mm')",
  "Windows:    $($os.Caption) $($os.Version) (build $($os.BuildNumber))",
  "CPU:        $($cpu.Name.Trim()) ($($cpu.NumberOfCores) cores, $($cpu.NumberOfLogicalProcessors) threads)",
  "RAM:        $ramGB GB",
  "Disk:       $(if ($disk) { "$($disk.FriendlyName) ($($disk.MediaType), $($disk.BusType))" } else { 'unknown' }) holding $Folder",
  "qlite:      $QLite $qliteVer (sha256 $(if (-not $SkipQLite) { (Get-FileHash -LiteralPath $QLite).Hash.Substring(0,12) }))",
  "Flick:      $(if (-not $SkipFlick) { "$Flick $((Get-Item -LiteralPath $Flick).VersionInfo.ProductVersion) (sha256 $((Get-FileHash -LiteralPath $Flick).Hash.Substring(0,12)))" } else { '(not run)' })",
  "PeekIt:     $(if (-not $SkipPeekIt) { "$PeekIt $((Get-Item -LiteralPath $PeekIt).VersionInfo.ProductVersion) (sha256 $((Get-FileHash -LiteralPath $PeekIt).Hash.Substring(0,12)))" } else { '(not run)' })",
  "Peek:       $(if ($Peek) { "$PeekUi $((Get-Item -LiteralPath $PeekUi).VersionInfo.ProductVersion) (PowerToys $((Get-Item -LiteralPath $PowerToys).VersionInfo.ProductVersion))" } else { '(not run)' })",
  "Invoke:     $Invoke$(if ($Invoke -eq 'Space') { ' (Space pressed in Explorer, one app running at a time)' } else { ' (qlite.exe <file>; QuickLook pipe)' })",
  "QuickLook:  $QuickLook $qlVer",
  "QL plugins: $(if ($qlPluginList.Count) { $qlPluginList -join ', ' } else { '(none)' })",
  "Runs:       $Runs per file per app, after 1 warm-up; settle = no change for $StableMs ms; timeout $TimeoutMs ms"
)
$sys | Set-Content -Encoding UTF8 (Join-Path $Out "system.txt")
$sys | Write-Host

# ------------------------------------------------------------------------------------------------
# Runs
# ------------------------------------------------------------------------------------------------
$rows = New-Object System.Collections.Generic.List[object]
function Add-Row($app, $file, $run, $res, $extraPrivMB, $extraWsMB) {
  $row = [pscustomobject]@{
    App            = $app
    File           = $file.Name
    Ext            = $file.Extension.TrimStart('.').ToLower()
    SizeKB         = [math]::Round($file.Length / 1KB)
    Run            = $run
    Shown          = $res.Shown
    Settled        = $res.Settled
    WindowMs       = [math]::Round($res.WindowMs, 1)
    PreviewMs      = [math]::Round($res.PreviewMs, 1)
    CpuMs          = [math]::Round($res.CpuMs, 1)
    PeakPrivateMB  = [math]::Round($res.PeakPrivateMB + $extraPrivMB, 1)
    PeakWorkingSetMB = [math]::Round($res.PeakWorkingSetMB + $extraWsMB, 1)
    IdleBeforeMB   = [math]::Round($res.BasePrivateMB + $extraPrivMB, 1)
    WindowSize     = "$($res.Width)x$($res.Height)"
    Frames         = $res.Frames
    Changes        = $res.Changes
    BlankFrames    = $res.BlankFrames
    Processes      = $res.Processes
  }
  $rows.Add($row)
  $row | Export-Csv -LiteralPath $runsCsv -Append -NoTypeInformation -Encoding UTF8
  Write-Host ("  {0,-22} run {1}: {2,7} ms  cpu {3,7} ms  peak {4,6} MB private{5}" -f $app, $run, $row.PreviewMs, $row.CpuMs, $row.PeakPrivateMB, $(if (-not $res.Settled) { "  (did not settle)" } else { "" }))
}

function Shot($app, $file) { Join-Path $Out ("shots\" + ($app -replace '[^\w-]', '_') + "__" + ($file.Name -replace '[^\w.-]', '_') + ".png") }

function Run-QLite($file, $run) {
  $png = if ($run -eq $Runs) { Shot "qlite" $file } else { $null }
  $res = [Qlb]::Measure($QLite, $file.FullName, $null, $null, $null, $TimeoutMs, $StableMs, $png, $false)
  Close-QLite $res
  if ($run -gt 0) { Add-Row "qlite" $file $run $res $helperMB $helperWsMB }
  Start-Sleep -Milliseconds $PauseMs
}
# Processes QuickLook's viewers use outside its own process tree: preview-handler hosts, WebView2,
# and the Office apps that serve Office preview handlers. Windowless ones only (see Tracker).
$qlHelpers = @("prevhost.exe", "dllhost.exe", "msedgewebview2.exe", "WINWORD.EXE", "EXCEL.EXE", "POWERPNT.EXE", "OUTLOOK.EXE")
# (Outlook only when a preview starts it: a running Outlook is usually syncing mail, not previewing)
$qlResidentHelpers = @("WINWORD.EXE", "EXCEL.EXE", "POWERPNT.EXE")
function Run-QuickLook($label, $qlProc, $file, $run) {
  $png = if ($run -eq $Runs) { Shot $label $file } else { $null }
  $res = [Qlb]::Measure($null, $file.FullName, [uint32[]]@($qlProc.Id), $qlHelpers, $qlResidentHelpers, $TimeoutMs, $StableMs, $png, $false)
  Close-QuickLookPreview $res.Hwnd
  if ($run -gt 0) { Add-Row $label $file $run $res 0 0 }
  Start-Sleep -Milliseconds $PauseMs
}

# qlite Helper idle RAM, added to each qlite row: it is resident like QuickLook.exe is.
$helperMB = 0
$helperWsMB = 0
if (-not $SkipQLite -and $Invoke -eq "Pipe") {
  # Use the Helper that is already running if there is one; otherwise start one for the measurement.
  $isHelper = { param($p) $p.CommandLine -notmatch '\.exe"?\s+\S' -or $p.CommandLine -match '\s--helper\b' }
  $existing = Get-CimInstance Win32_Process -Filter "Name='qlite.exe'" |
    Where-Object { $_.SessionId -eq (Get-Process -Id $PID).SessionId -and (& $isHelper $_) } | Select-Object -First 1
  $started = $null
  if ($existing) { $hp = Get-Process -Id $existing.ProcessId }
  else { $started = Start-Process -FilePath $QLite -ArgumentList "--helper" -PassThru; Start-Sleep -Seconds 3; $hp = $started }
  $hp.Refresh()
  $helperMB = [math]::Round($hp.PrivateMemorySize64 / 1MB, 1)
  $helperWsMB = [math]::Round($hp.WorkingSet64 / 1MB, 1)
  if ($started -and -not $started.HasExited) { Stop-Process -Id $started.Id -ErrorAction SilentlyContinue }
  Write-Host "qlite Helper idle: $helperMB MB private, $helperWsMB MB working set"
}

$modes = switch ($Plugins) { "AsInstalled" { @("on") } "Off" { @("off") } default { @("on", "off") } }
if ($SkipQuickLook) { $modes = @("none") }
if ($qlPluginList.Count -eq 0 -and $modes -contains "off" -and $modes.Count -gt 1) {
  Write-Host "No QuickLook user plugins installed: running QuickLook once (= no plugins)."
  $modes = @("off-only")
}

$qlWasRunning = [bool](Get-Process QuickLook -ErrorAction SilentlyContinue)
$qliteDone = $SkipQLite
$idle = @()
if ($Invoke -eq "Space") {
  # ---- -Invoke Space: real Space presses in Explorer, one app at a time ------------------------
  $mySession = (Get-Process -Id $PID).SessionId
  function Get-SessionProcs($name) { @(Get-CimInstance Win32_Process -Filter "Name='$name'" | Where-Object { $_.SessionId -eq $mySession }) }
  function Stop-QLiteAll {
    $procs = @(Get-SessionProcs "qlite.exe")
    foreach ($p in $procs) { Stop-Process -Id $p.ProcessId -Force -ErrorAction SilentlyContinue }
    foreach ($p in $procs) { Wait-Process -Id $p.ProcessId -Timeout 5 -ErrorAction SilentlyContinue }
  }
  function Stop-FlickAll {
    $procs = @(Get-SessionProcs "Flick.exe")
    if (-not $procs.Count) { return }
    if (-not $SkipFlick) { & $Flick --exit; Start-Sleep -Milliseconds 500 }
    foreach ($p in $procs) {
      if (Get-Process -Id $p.ProcessId -ErrorAction SilentlyContinue) {
        Wait-Process -Id $p.ProcessId -Timeout 5 -ErrorAction SilentlyContinue
        Stop-Process -Id $p.ProcessId -Force -ErrorAction SilentlyContinue
      }
    }
  }
  function Stop-PeekItAll {
    $procs = @(Get-SessionProcs "peekit.exe")
    foreach ($p in $procs) { Stop-Process -Id $p.ProcessId -Force -ErrorAction SilentlyContinue }
    foreach ($p in $procs) { Wait-Process -Id $p.ProcessId -Timeout 5 -ErrorAction SilentlyContinue }
  }
  # A process and everything started under it (PeekIt's WebView2 processes are its children).
  function Tree-Pids([int]$root) {
    $all = @(Get-CimInstance Win32_Process | Select-Object ProcessId, ParentProcessId)
    $out = @($root); $i = 0
    while ($i -lt $out.Count) { $out += @($all | Where-Object { $_.ParentProcessId -eq $out[$i] } | ForEach-Object { [int]$_.ProcessId }); $i++ }
    $out
  }
  function Idle-Row($app, $when, [int[]]$pids) {
    $priv = 0; $ws = 0
    foreach ($id in $pids) { $p = Get-Process -Id $id -ErrorAction SilentlyContinue; if ($p) { $p.Refresh(); $priv += $p.PrivateMemorySize64; $ws += $p.WorkingSet64 } }
    [pscustomobject]@{ App = $app; When = $when; PrivateMB = [math]::Round($priv / 1MB, 1); WorkingSetMB = [math]::Round($ws / 1MB, 1) }
  }

  # qlite reads its preview key from your settings; this script presses Space.
  $qliteSettings = Join-Path $env:APPDATA "qlite\settings.toml"
  if (-not $SkipQLite -and (Test-Path -LiteralPath $qliteSettings)) {
    $m = [regex]::Match((Get-Content -Raw -LiteralPath $qliteSettings), '(?m)^\s*preview\s*=\s*"([^"]*)"')
    if ($m.Success -and $m.Groups[1].Value -ne "space") { throw "qlite's preview key in $qliteSettings is '$($m.Groups[1].Value)'; set it to space for this run." }
  }

  # The qlite Helper you were running, to start again at the end.
  $isHelper = { param($p) $p.CommandLine -notmatch '\.exe"?\s+\S' -or $p.CommandLine -match '\s--helper\b' }
  $yours = Get-SessionProcs "qlite.exe" | Where-Object { & $isHelper $_ } | Select-Object -First 1
  $yoursExe = if ($yours) { $yours.ExecutablePath } else { $null }
  $yoursArgs = if ($yours -and $yours.CommandLine -match '^\s*("[^"]*"|\S+)\s*(.*)$') { $matches[2].Trim() } else { '' }

  # Everything that hooks Space goes first (QuickLook is started again at the end if it was running).
  $qlRestart = (Get-Process QuickLook -ErrorAction SilentlyContinue | Select-Object -First 1).Path
  Stop-QLiteAll
  Stop-FlickAll
  Stop-PeekItAll
  Stop-QuickLook

  # Explorer on the folder.
  $shell = New-Object -ComObject Shell.Application
  Start-Process explorer.exe -ArgumentList "/select,`"$($files[0].FullName)`""
  $win = $null
  $until = (Get-Date).AddSeconds(15)
  while (-not $win -and (Get-Date) -lt $until) {
    Start-Sleep -Milliseconds 200
    foreach ($w in @($shell.Windows())) { try { if ($w.Document.Folder.Self.Path -eq $Folder) { $win = $w } } catch { } }
  }
  if (-not $win) { throw "No Explorer window on $Folder appeared" }
  $explorer = [IntPtr][int64]$win.HWND
  Start-Sleep -Milliseconds 800

  function Ensure-Explorer {
    if (-not [Qlb]::Front($explorer, $true)) {
      Start-Sleep -Milliseconds 200
      if (-not [Qlb]::Front($explorer, $true)) { throw "Couldn't bring the Explorer window to the front" }
    }
  }
  function Select-File($file) {
    $item = $win.Document.Folder.ParseName($file.Name)
    $win.Document.SelectItem($item, 29)   # select, deselect the rest, scroll into view, focus
  }
  function Close-Space($app, $res, $qlProc) {
    if ($res.Hwnd -eq [IntPtr]::Zero -or [Qlb]::WindowGone($res.Hwnd)) { return }
    if ($app -eq "Peek") {
      # Esc in Peek's own window closes it.
      [void][Qlb]::Front($res.Hwnd, $false)
      [Qlb]::Tap(0x1B, 0x01)
    } else {
      Ensure-Explorer
      [Qlb]::Tap(0x20, 0x39)
    }
    $t = [Diagnostics.Stopwatch]::StartNew()
    while (-not [Qlb]::WindowGone($res.Hwnd) -and $t.ElapsedMilliseconds -lt 3000) { Start-Sleep -Milliseconds 20 }
    if ([Qlb]::WindowGone($res.Hwnd)) { return }
    Write-Host "  (Space did not close the $app preview; closing it another way)"
    switch -Wildcard ($app) {
      "qlite"     { [Qlb]::CloseWindow($res.Hwnd) }
      "Flick"     { [void][Qlb]::Front($res.Hwnd, $false); [Qlb]::Tap(0x1B, 0x01) }
      "PeekIt"    { [void][Qlb]::Front($res.Hwnd, $false); [Qlb]::Tap(0x20, 0x39) }   # Space in its own window hides it
      "Peek"      { [Qlb]::CloseWindow($res.Hwnd) }
      "QuickLook*" { [Qlb]::PipeSend("QuickLook.App.PipeMessages.Close", "", 2000) | Out-Null }
    }
    $t.Restart()
    while (-not [Qlb]::WindowGone($res.Hwnd) -and $t.ElapsedMilliseconds -lt 3000) { Start-Sleep -Milliseconds 50 }
  }
  function Run-Space($app, [uint32[]]$roots, $extra, $resident, $file, $run) {
    Select-File $file
    Ensure-Explorer
    $png = if ($run -eq $Runs) { Shot $app $file } else { $null }
    $res = [Qlb]::Measure($null, $file.FullName, $roots, $extra, $resident, $TimeoutMs, $StableMs, $png, $true)
    Close-Space $app $res
    if ($run -gt 0) { Add-Row $app $file $run $res 0 0 }
    Start-Sleep -Milliseconds $PauseMs
  }
  function Run-All($app, [uint32[]]$roots, $extra, $resident) {
    Write-Host "`n=== $app ==="
    foreach ($f in $files) {
      Write-Host $f.Name
      for ($run = 0; $run -le $Runs; $run++) { Run-Space $app $roots $extra $resident $f $run }
    }
  }

  try {
    if (-not $SkipQLite) {
      $h = Start-Process -FilePath $QLite -ArgumentList "--helper" -WorkingDirectory (Split-Path -Parent $QLite) -PassThru
      Start-Sleep -Seconds 3
      $idle += Idle-Row "qlite" "Helper idle" @($h.Id)
      Run-All "qlite" @($h.Id) $null $null
      $viewers = @(Get-SessionProcs "qlite.exe" | Where-Object { $_.ProcessId -ne $h.Id } | ForEach-Object { [int]$_.ProcessId })
      $idle += Idle-Row "qlite" "just after the last preview (Helper + hidden Viewer)" (@($h.Id) + $viewers)
      Start-Sleep -Seconds 6
      $viewers = @(Get-SessionProcs "qlite.exe" | Where-Object { $_.ProcessId -ne $h.Id } | ForEach-Object { [int]$_.ProcessId })
      $idle += Idle-Row "qlite" "6 s after the last preview" (@($h.Id) + $viewers)
      Stop-QLiteAll
    }
    if (-not $SkipPeekIt) {
      $pp = Start-Process -FilePath $PeekIt -WorkingDirectory (Split-Path -Parent $PeekIt) -PassThru
      Start-Sleep -Seconds 8   # its WebView2 starts in the background
      $idle += Idle-Row "PeekIt" "after start" (Tree-Pids $pp.Id)
      Run-All "PeekIt" @($pp.Id) $null $null
      $idle += Idle-Row "PeekIt" "after all previews" (Tree-Pids $pp.Id)
      Stop-PeekItAll
    }
    if (-not $SkipFlick) {
      $fp = Start-Process -FilePath $Flick -WorkingDirectory (Split-Path -Parent $Flick) -PassThru
      $until = (Get-Date).AddSeconds(15)
      while (-not [Qlb]::WindowClassExists("FlickPreview") -and (Get-Date) -lt $until) { Start-Sleep -Milliseconds 200 }
      Start-Sleep -Seconds 3
      $idle += Idle-Row "Flick" "after start" @($fp.Id)
      Run-All "Flick" @($fp.Id) $null $null
      $idle += Idle-Row "Flick" "after all previews" @($fp.Id)
      Stop-FlickAll
    }
    foreach ($mode in $modes) {
      if ($mode -eq "none") { continue }
      $label = if ($mode -eq "on" -and $qlPluginList.Count) { "QuickLook+plugins" } else { "QuickLook" }
      Stop-QuickLook
      if ($mode -eq "off" -and (Test-Path -LiteralPath $qlPluginDir)) {
        Rename-Item -LiteralPath $qlPluginDir -NewName (Split-Path -Leaf $qlPluginsOff)
      }
      $qlProc = Start-QuickLook
      $idle += Idle-Row $label "after start" @($qlProc.Id)
      Run-All $label @($qlProc.Id) $qlHelpers $qlResidentHelpers
      $idle += Idle-Row $label "after all previews" @($qlProc.Id)
      Stop-QuickLook
      if ($mode -eq "off" -and (Test-Path -LiteralPath $qlPluginsOff) -and -not (Test-Path -LiteralPath $qlPluginDir)) {
        Rename-Item -LiteralPath $qlPluginsOff -NewName "QuickLook.Plugin"
      }
    }
    if ($Peek) {
      # PowerToys stays as you have it (its other tools keep running); only Peek's own process
      # and what it starts are counted. Peek uses Ctrl+Space, so the Space apps above were
      # never triggered by it, and they are all stopped now.
      if (-not (Get-Process PowerToys -ErrorAction SilentlyContinue)) {
        Start-Process -FilePath $PowerToys | Out-Null
        Start-Sleep -Seconds 10
      }
      [Qlb]::CtrlSpace = $true
      $peekProc = Get-Process "PowerToys.Peek.UI" -ErrorAction SilentlyContinue | Select-Object -First 1
      if (-not $peekProc) {
        # Peek starts on its first use: open and close one preview to get it going.
        Select-File $files[0]; Ensure-Explorer; [Qlb]::PressPreviewKey()
        $until = (Get-Date).AddSeconds(20)
        while (-not $peekProc -and (Get-Date) -lt $until) { Start-Sleep -Milliseconds 200; $peekProc = Get-Process "PowerToys.Peek.UI" -ErrorAction SilentlyContinue | Select-Object -First 1 }
        if (-not $peekProc) { throw "Ctrl+Space did not start PowerToys Peek: is Peek turned on, with its shortcut at Ctrl+Space?" }
        Start-Sleep -Seconds 3
        $h0 = [Qlb]::FindPreviewWindow([uint32]$peekProc.Id)
        if ($h0 -ne [IntPtr]::Zero) { [void][Qlb]::Front($h0, $false); [Qlb]::Tap(0x1B, 0x01); Start-Sleep -Seconds 1 }
      }
      $idle += Idle-Row "Peek" "Peek process idle" (Tree-Pids $peekProc.Id)
      $ptMain = Get-Process PowerToys -ErrorAction SilentlyContinue | Select-Object -First 1
      if ($ptMain) { $idle += Idle-Row "Peek" "PowerToys runner (not counted in previews)" @($ptMain.Id) }
      Run-All "Peek" @($peekProc.Id) $qlHelpers $qlResidentHelpers
      $idle += Idle-Row "Peek" "Peek process after all previews" (Tree-Pids $peekProc.Id)
      [Qlb]::CtrlSpace = $false
    }
  } finally {
    [Qlb]::CtrlSpace = $false
    Stop-QLiteAll
    Stop-FlickAll
    Stop-PeekItAll
    if ($qlPluginsOff -and (Test-Path -LiteralPath $qlPluginsOff)) {
      Stop-QuickLook
      if (-not (Test-Path -LiteralPath $qlPluginDir)) { Rename-Item -LiteralPath $qlPluginsOff -NewName "QuickLook.Plugin" }
    }
    if ($qlRestart -and -not (Get-Process QuickLook -ErrorAction SilentlyContinue)) { Start-Process -FilePath $qlRestart | Out-Null }
    elseif (-not $qlRestart) { Stop-QuickLook }
    if ($yoursExe) {
      if ($yoursArgs) { Start-Process -FilePath $yoursExe -ArgumentList $yoursArgs -WorkingDirectory (Split-Path -Parent $yoursExe) | Out-Null }
      else { Start-Process -FilePath $yoursExe -WorkingDirectory (Split-Path -Parent $yoursExe) | Out-Null }
    }
    try { $win.Quit() } catch { }
  }
} else {
try {
  foreach ($mode in $modes) {
    $label = if ($mode -eq "on" -and $qlPluginList.Count) { "QuickLook+plugins" } else { "QuickLook" }
    $qlProc = $null
    if ($mode -ne "none") {
      Stop-QuickLook
      if ($mode -eq "off" -and (Test-Path -LiteralPath $qlPluginDir)) {
        Rename-Item -LiteralPath $qlPluginDir -NewName (Split-Path -Leaf $qlPluginsOff)
      }
      $qlProc = Start-QuickLook
      $qlProc.Refresh()
      $idle += [pscustomobject]@{ App = $label; When = "after start"; PrivateMB = [math]::Round($qlProc.PrivateMemorySize64 / 1MB, 1); WorkingSetMB = [math]::Round($qlProc.WorkingSet64 / 1MB, 1) }
    }
    Write-Host "`n=== $label ==="
    foreach ($f in $files) {
      Write-Host $f.Name
      for ($run = 0; $run -le $Runs; $run++) {
        # alternate which app goes first in each round
        $order = if ($run % 2 -eq 0) { @("ql", "qlite") } else { @("qlite", "ql") }
        foreach ($who in $order) {
          if ($who -eq "qlite" -and -not $qliteDone) { Run-QLite $f $run }
          if ($who -eq "ql" -and $qlProc) { Run-QuickLook $label $qlProc $f $run }
        }
      }
    }
    $qliteDone = $true
    if ($qlProc) {
      $qlProc.Refresh()
      $idle += [pscustomobject]@{ App = $label; When = "after all previews"; PrivateMB = [math]::Round($qlProc.PrivateMemorySize64 / 1MB, 1); WorkingSetMB = [math]::Round($qlProc.WorkingSet64 / 1MB, 1) }
    }
  }
} finally {
  if ($qlPluginsOff -and (Test-Path -LiteralPath $qlPluginsOff)) {
    Stop-QuickLook
    if (-not (Test-Path -LiteralPath $qlPluginDir)) { Rename-Item -LiteralPath $qlPluginsOff -NewName "QuickLook.Plugin" }
  }
  if ($qlWasRunning -and -not (Get-Process QuickLook -ErrorAction SilentlyContinue)) { Start-Process -FilePath $QuickLook | Out-Null }
  elseif (-not $qlWasRunning) { Stop-QuickLook }
}
if (-not $SkipQLite) { $idle = @([pscustomobject]@{ App = "qlite"; When = "Helper idle"; PrivateMB = $helperMB; WorkingSetMB = $helperWsMB }) + $idle }
}
$idle | Export-Csv -LiteralPath (Join-Path $Out "idle.csv") -NoTypeInformation -Encoding UTF8

# ------------------------------------------------------------------------------------------------
# Summary
# ------------------------------------------------------------------------------------------------
function Median($xs) { $s = @($xs | ForEach-Object { [double]$_ } | Sort-Object); if (-not $s.Count) { return $null }; $s[[int][math]::Floor(($s.Count - 1) / 2)] }

$summary = $rows | Group-Object App, File | ForEach-Object {
  $g = $_.Group
  $ok = @($g | Where-Object { $_.Settled })
  [pscustomobject]@{
    File            = $g[0].File
    Ext             = $g[0].Ext
    SizeKB          = $g[0].SizeKB
    App             = $g[0].App
    Runs            = $g.Count
    Settled         = $ok.Count
    PreviewMs       = Median ($ok.PreviewMs)
    CpuMs           = Median ($ok.CpuMs)
    PeakPrivateMB   = Median ($g.PeakPrivateMB)
    PeakWorkingSetMB = Median ($g.PeakWorkingSetMB)
    WindowSize      = $g[-1].WindowSize
  }
} | Sort-Object File, App
$summary | Export-Csv -LiteralPath (Join-Path $Out "summary.csv") -NoTypeInformation -Encoding UTF8

$apps = @($summary | Select-Object -ExpandProperty App -Unique)
$md = New-Object System.Collections.Generic.List[string]
$md.Add("Median of $Runs runs. Time = from $(if ($Invoke -eq 'Space') { 'the Space press' } else { 'the request' }) until the preview stops changing. CPU = all cores. RAM = peak private bytes of all the app's processes (qlite includes its Helper).")
$md.Add("")
$md.Add("| File | Size | " + (($apps | ForEach-Object { "$_ time | $_ CPU | $_ RAM" }) -join " | ") + " |")
$md.Add("|---|---:|" + (($apps | ForEach-Object { "---:|---:|---:" }) -join "|") + "|")
foreach ($grp in ($summary | Group-Object File)) {
  $cells = foreach ($a in $apps) {
    $r = $grp.Group | Where-Object App -eq $a | Select-Object -First 1
    if (-not $r) { "", "", "" }
    elseif ($r.Settled -eq 0) { "no preview", "", "" }
    else { ("{0:N0} ms" -f $r.PreviewMs), ("{0:N0} ms" -f $r.CpuMs), ("{0:N0} MB" -f $r.PeakPrivateMB) }
  }
  $md.Add("| $($grp.Name) | $([math]::Round($grp.Group[0].SizeKB)) KB | " + ($cells -join " | ") + " |")
}
$md.Add("")
$md.Add("Idle memory:")
foreach ($i in $idle) { $md.Add("- $($i.App) ($($i.When)): $($i.PrivateMB) MB private") }
$md.Add("")
$md.Add('```')
$sys | ForEach-Object { $md.Add($_) }
$md.Add('```')
$md | Set-Content -Encoding UTF8 (Join-Path $Out "summary.md")

# Side-by-side screenshots, to check each "preview" really shows the file.
$html = New-Object System.Collections.Generic.List[string]
$html.Add("<!doctype html><meta charset=utf-8><title>qlite vs Flick vs QuickLook</title><style>body{font:14px sans-serif;margin:16px}td{vertical-align:top;padding:4px}img{max-width:420px;border:1px solid #ccc}</style><table><tr><th>File</th>" + (($apps | ForEach-Object { "<th>$_</th>" }) -join "") + "</tr>")
foreach ($f in $files) {
  $cells = foreach ($a in $apps) {
    $p = Shot $a $f
    if (Test-Path -LiteralPath $p) { "<td><img src='$([IO.Path]::GetFileName($p))'></td>" } else { "<td>-</td>" }
  }
  $html.Add("<tr><td>$([Net.WebUtility]::HtmlEncode($f.Name))</td>$($cells -join '')</tr>")
}
$html.Add("</table>")
$html | Set-Content -Encoding UTF8 (Join-Path $Out "shots\report.html")

Get-Content (Join-Path $Out "summary.md") | Write-Host
Write-Host "`nResults in $Out (open shots\report.html to check each preview)"
