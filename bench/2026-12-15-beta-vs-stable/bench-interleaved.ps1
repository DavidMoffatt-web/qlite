# bench-interleaved.ps1: qlite stable vs beta, interleaved per file. Measuring code (Qlb) copied unchanged
# from compare-quicklook.ps1 (src\ql-1214c\dist, lines 86-568).
$ErrorActionPreference = "Stop"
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
# Interleaved driver (2026-12-15): two qlite builds, same file back to back, alternating which goes
# first. Before each build's turn every qlite.exe is stopped and that build's Helper is started
# (with --debug, so the debug log shows viewer_spawn container true/false). Rows go to runs.csv
# as they happen and summary.md is rewritten after every file, so a stopped run is still usable.
# ------------------------------------------------------------------------------------------------
$Out = $PSScriptRoot
$Builds = [ordered]@{ stable = (Join-Path $Out "stable\qlite.exe"); beta = (Join-Path $Out "beta\qlite.exe") }
foreach ($b in $Builds.Keys) { if (-not (Test-Path -LiteralPath $Builds[$b])) { throw "missing $($Builds[$b])" } }
# The bench corpus: every file in manifest.csv, nothing else (see bench/corpus/README.md in the repo).
# On the bench PC the result folder sits beside the corpus (bench\<run>\ and bench\corpus\);
# set QLITE_BENCH_CORPUS to use a corpus folder somewhere else.
$Corpus = if ($env:QLITE_BENCH_CORPUS) { $env:QLITE_BENCH_CORPUS } else { Join-Path (Split-Path -Parent $PSScriptRoot) "corpus" }
$Manifest = Join-Path $Corpus "manifest.csv"
$Sets = [ordered]@{ A = (Join-Path $Corpus "A"); B = (Join-Path $Corpus "B"); C = (Join-Path $Corpus "C") }
# Refuse to start unless the corpus folder matches the manifest exactly (count, names, SHA-256).
$man = @(Import-Csv -LiteralPath $Manifest)
$problems = @()
$listed = @{}
foreach ($m in $man) {
  $p = Join-Path (Join-Path $Corpus $m.Set) $m.File
  $listed[$p.ToLower()] = $true
  if (-not (Test-Path -LiteralPath $p)) { $problems += "missing: $($m.Set)\$($m.File)"; continue }
  if (-not $m.SHA256) { $problems += "no SHA-256 in manifest: $($m.Set)\$($m.File)"; continue }
  if ((Get-FileHash -LiteralPath $p).Hash -ne $m.SHA256.ToUpper()) { $problems += "changed: $($m.Set)\$($m.File)" }
}
foreach ($x in @(Get-ChildItem -LiteralPath $Corpus -Recurse -File | Where-Object { $_.Name -ne "manifest.csv" })) {
  if (-not $listed.ContainsKey($x.FullName.ToLower())) { $problems += "not in manifest: $($x.FullName)" }
}
if ($problems.Count) { $problems | Write-Host; throw "Corpus does not match manifest.csv ($($problems.Count) problems): not starting." }
Write-Host "Corpus OK: $($man.Count) files match manifest.csv"
$Runs = 3; $StableMs = 1000; $PauseMs = 150; $TimeoutMs = 20000
$runsCsv = Join-Path $Out "runs.csv"
$filesCsv = Join-Path $Out "files.csv"
$summaryMd = Join-Path $Out "summary.md"
$logPath = Join-Path $env:LOCALAPPDATA "qlite\qlite-debug.log"
$stopFlag = Join-Path $Out "STOP"   # create this file to stop cleanly after the current file
New-Item -ItemType Directory -Force -Path (Join-Path $Out "shots") | Out-Null
$mySession = (Get-Process -Id $PID).SessionId

# File order: round-robin over extensions across all three sets (the "-medium" file of a type
# first), so a run stopped early still covers many types.
$all = @()
foreach ($set in $Sets.Keys) {
  $all += @(Get-ChildItem -LiteralPath $Sets[$set] -File | Where-Object { -not ($_.Attributes -band [IO.FileAttributes]::Hidden) } |
    ForEach-Object { [pscustomobject]@{ Set = $set; File = $_ } })
}
$groups = @($all | Group-Object { $_.File.Extension.ToLower() } | Sort-Object Name | ForEach-Object {
    ,@($_.Group | Sort-Object @{ e = { if ($_.File.BaseName -match '-medium$') { 0 } else { 1 } } }, @{ e = { $_.Set } }, @{ e = { $_.File.Name } })
  })
$order = New-Object System.Collections.Generic.List[object]
for ($i = 0; ; $i++) {
  $added = 0
  foreach ($g in $groups) { if ($i -lt $g.Count) { $order.Add($g[$i]); $added++ } }
  if (-not $added) { break }
}
Write-Host "$($order.Count) files in $($groups.Count) types"

# Resume: skip files already complete in files.csv.
$done = @{}
if (Test-Path -LiteralPath $filesCsv) { Import-Csv -LiteralPath $filesCsv | ForEach-Object { $done["$($_.Set)|$($_.File)"] = $true } }

function Get-SessionProcs($name) { @(Get-CimInstance Win32_Process -Filter "Name='$name'" | Where-Object { $_.SessionId -eq $mySession }) }
function Stop-QLiteAll {
  $procs = @(Get-SessionProcs "qlite.exe")
  foreach ($p in $procs) { Stop-Process -Id $p.ProcessId -Force -ErrorAction SilentlyContinue }
  foreach ($p in $procs) { Wait-Process -Id $p.ProcessId -Timeout 5 -ErrorAction SilentlyContinue }
}
function PrivMB([int]$id) { $p = Get-Process -Id $id -ErrorAction SilentlyContinue; if ($p) { $p.Refresh(); [math]::Round($p.PrivateMemorySize64 / 1MB, 1) } else { -1 } }

# Debug log reader: new viewer_spawn lines since the last read.
$script:logPos = if (Test-Path -LiteralPath $logPath) { (Get-Item -LiteralPath $logPath).Length } else { 0 }
function Read-NewLog {
  if (-not (Test-Path -LiteralPath $logPath)) { return @() }
  $fs = [IO.File]::Open($logPath, 'Open', 'Read', 'ReadWrite,Delete')
  try {
    if ($fs.Length -lt $script:logPos) { $script:logPos = 0 }
    [void]$fs.Seek($script:logPos, 'Begin')
    $sr = New-Object IO.StreamReader($fs)
    $text = $sr.ReadToEnd()
    $script:logPos = $fs.Length
  } finally { $fs.Dispose() }
  @($text -split "`n" | Where-Object { $_ -match '"event":"viewer_spawn"' } | ForEach-Object { try { $_ | ConvertFrom-Json } catch { } })
}

# One Explorer window per set folder.
$shell = New-Object -ComObject Shell.Application
$explorers = @{}
function Get-Explorer($set) {
  $folder = $Sets[$set]
  if ($explorers.ContainsKey($set)) {
    $w = $explorers[$set]
    $ok = try { $w.Document.Folder.Self.Path -eq $folder } catch { $false }
    if ($ok) { return $w }
  }
  foreach ($w in @($shell.Windows())) { try { if ($w.Document.Folder.Self.Path -eq $folder) { $explorers[$set] = $w; return $w } } catch { } }
  $first = Get-ChildItem -LiteralPath $folder -File | Select-Object -First 1
  Start-Process explorer.exe -ArgumentList "/select,`"$($first.FullName)`""
  $until = (Get-Date).AddSeconds(15)
  while ((Get-Date) -lt $until) {
    Start-Sleep -Milliseconds 200
    foreach ($w in @($shell.Windows())) { try { if ($w.Document.Folder.Self.Path -eq $folder) { $explorers[$set] = $w; Start-Sleep -Milliseconds 800; return $w } } catch { } }
  }
  throw "No Explorer window on $folder appeared"
}
function Ensure-Explorer($w) {
  $h = [IntPtr][int64]$w.HWND
  if (-not [Qlb]::Front($h, $true)) { Start-Sleep -Milliseconds 200; if (-not [Qlb]::Front($h, $true)) { throw "Couldn't bring Explorer to the front" } }
}
function Select-File($w, $file) { $item = $w.Document.Folder.ParseName($file.Name); $w.Document.SelectItem($item, 29) }
function Close-Space($w, $res) {
  if ($res.Hwnd -eq [IntPtr]::Zero -or [Qlb]::WindowGone($res.Hwnd)) { return }
  Ensure-Explorer $w
  [Qlb]::Tap(0x20, 0x39)
  $t = [Diagnostics.Stopwatch]::StartNew()
  while (-not [Qlb]::WindowGone($res.Hwnd) -and $t.ElapsedMilliseconds -lt 3000) { Start-Sleep -Milliseconds 20 }
  if (-not [Qlb]::WindowGone($res.Hwnd)) {
    Write-Host "  (Space did not close the preview; closing it another way)"
    [Qlb]::CloseWindow($res.Hwnd)
    $t.Restart(); while (-not [Qlb]::WindowGone($res.Hwnd) -and $t.ElapsedMilliseconds -lt 3000) { Start-Sleep -Milliseconds 50 }
  }
}

# Small grey thumbnail of a screenshot, to compare the two builds' final frames.
Add-Type -AssemblyName System.Drawing
function Thumb($png) {
  if (-not $png -or -not (Test-Path -LiteralPath $png)) { return $null }
  $src = [Drawing.Bitmap]::FromFile($png)
  try {
    $t = New-Object Drawing.Bitmap 48, 48
    $g = [Drawing.Graphics]::FromImage($t); $g.DrawImage($src, 0, 0, 48, 48); $g.Dispose()
    $v = New-Object 'double[]' (48 * 48)
    for ($y = 0; $y -lt 48; $y++) { for ($x = 0; $x -lt 48; $x++) { $c = $t.GetPixel($x, $y); $v[$y * 48 + $x] = ($c.R + $c.G + $c.B) / 3.0 } }
    $t.Dispose(); , $v
  } finally { $src.Dispose() }
}
function ThumbDiff($a, $b) { if (-not $a -or -not $b) { return -1 }; $s = 0.0; for ($i = 0; $i -lt $a.Length; $i++) { $s += [math]::Abs($a[$i] - $b[$i]) }; [math]::Round($s / $a.Length, 1) }
function Distinctish($a) { if (-not $a) { return 0 }; [math]::Round(($a | Measure-Object -StandardDeviation).StandardDeviation, 1) }

function Median($xs) { $s = @($xs | Where-Object { $_ -ne $null -and "$_" -ne "" } | ForEach-Object { [double]$_ } | Sort-Object); if (-not $s.Count) { return $null }; if ($s.Count % 2) { $s[($s.Count - 1) / 2] } else { ($s[$s.Count / 2 - 1] + $s[$s.Count / 2]) / 2 } }

$info = [ordered]@{}
foreach ($b in $Builds.Keys) {
  $e = Get-Item -LiteralPath $Builds[$b]
  $info[$b] = "$($e.VersionInfo.FileVersion), sha256 $((Get-FileHash -LiteralPath $e.FullName).Hash)"
}
$startedAt = Get-Date
$containerSeen = @{ true = 0; false = 0; missing = 0 }

function One-Turn($build, $entry, $firstOrSecond) {
  $file = $entry.File
  Stop-QLiteAll
  [void](Read-NewLog)
  $exe = $Builds[$build]
  $h = Start-Process -FilePath $exe -ArgumentList "--debug" -WorkingDirectory (Split-Path -Parent $exe) -PassThru
  Start-Sleep -Seconds 3
  $helperIdle = PrivMB $h.Id
  $w = Get-Explorer $entry.Set
  $rowsOut = @()
  $png = $null
  for ($run = 0; $run -le $Runs; $run++) {
    Select-File $w $file
    Ensure-Explorer $w
    $shot = if ($run -eq $Runs) { Join-Path $Out ("shots\" + $build + "__" + $entry.Set + "_" + ($file.Name -replace '[^\w.-]', '_') + ".png") } else { $null }
    $res = [Qlb]::Measure($null, $file.FullName, [uint32[]]@($h.Id), $null, $null, $TimeoutMs, $StableMs, $shot, $true)
    Close-Space $w $res
    if ($shot) { $png = $shot }
    if ($run -gt 0) {
      $rowsOut += [pscustomobject]@{
        Build = $build; Set = $entry.Set; File = $file.Name; Ext = $file.Extension.TrimStart('.').ToLower()
        SizeKB = [math]::Round($file.Length / 1KB); Turn = $firstOrSecond; Run = $run
        Shown = $res.Shown; Settled = $res.Settled
        WindowMs = [math]::Round($res.WindowMs, 1); PreviewMs = [math]::Round($res.PreviewMs, 1); CpuMs = [math]::Round($res.CpuMs, 1)
        PeakPrivateMB = [math]::Round($res.PeakPrivateMB, 1); PeakWorkingSetMB = [math]::Round($res.PeakWorkingSetMB, 1)
        IdleBeforeMB = [math]::Round($res.BasePrivateMB, 1); WindowSize = "$($res.Width)x$($res.Height)"
        Frames = $res.Frames; Changes = $res.Changes; BlankFrames = $res.BlankFrames; Processes = $res.Processes
        HelperIdleMB = $helperIdle; HelperAfterMB = $null; Container = $null; Time = (Get-Date -Format 'HH:mm:ss')
      }
    }
    Start-Sleep -Milliseconds $PauseMs
  }
  $helperAfter = PrivMB $h.Id
  $spawns = @(Read-NewLog | Where-Object { $_.pid -eq $h.Id })
  $cont = if (-not $spawns.Count) { "no-spawn-logged" } else { (@($spawns | ForEach-Object { if ($_.PSObject.Properties['container']) { "$($_.container)".ToLower() } else { "n/a" } }) | Sort-Object -Unique) -join "/" }
  foreach ($r in $rowsOut) { $r.HelperAfterMB = $helperAfter; $r.Container = $cont; $r | Export-Csv -LiteralPath $runsCsv -Append -NoTypeInformation -Encoding UTF8 }
  foreach ($r in $rowsOut) { Write-Host ("  {0,-6} run {1}: {2,7} ms  cpu {3,7} ms  peak {4,6} MB{5}" -f $build, $r.Run, $r.PreviewMs, $r.CpuMs, $r.PeakPrivateMB, $(if (-not $r.Settled) { "  (did not settle)" } else { "" })) }
  Write-Host "  $build helper idle $helperIdle MB, after $helperAfter MB, container $cont"
  [pscustomobject]@{ Rows = $rowsOut; Png = $png; Container = $cont; HelperAfter = $helperAfter; HelperIdle = $helperIdle }
}

function Write-Summary($note) {
  $fr = @(if (Test-Path -LiteralPath $filesCsv) { Import-Csv -LiteralPath $filesCsv })
  $both = @($fr | Where-Object { $_.Comparable -eq "True" })
  $md = New-Object System.Collections.Generic.List[string]
  $md.Add("# qlite 0.2.1 stable vs 0.2.2-beta.142 (AppContainer on): interleaved bench, $(Get-Date -Format 'yyyy-MM-dd')")
  $md.Add("")
  $md.Add("**Status:** $note. Files done: $($fr.Count) of $($order.Count) (started $($startedAt.ToString('HH:mm')), updated $(Get-Date -Format 'HH:mm:ss')).")
  $md.Add("")
  foreach ($b in $Builds.Keys) { $md.Add("- **$b**: ``$($Builds[$b])`` $($info[$b])") }
  $md.Add("- **Method:** Space pressed in Explorer (compare-quicklook.ps1 measuring code), qlite only. Per file: stable and beta back to back, alternating which goes first; before each build's turn every qlite.exe is stopped and that build's Helper started fresh with ``--debug``. 1 warm-up + $Runs runs, StableMs $StableMs, PauseMs $PauseMs, TimeoutMs $TimeoutMs. Corpus bench\corpus (all $($man.Count) files of manifest.csv; A = round-7 A + Adl, B = B + Bdl, C), in round-robin order by type.")
  $md.Add("- **Columns:** Time = Space press until the preview stops changing (ms). Peak RAM = peak private bytes of the Helper plus everything under it (Viewer, contained Viewer, decoders), MB. CPU = all cores, ms. Helper after = the Helper's own private bytes after the file's runs.")
  $md.Add("- **Container (beta):** $($containerSeen.true) beta files logged container true, $($containerSeen.false) false, $($containerSeen.missing) with no spawn logged.")
  $md.Add("")
  $md.Add("## Medians over the $($both.Count) files both builds previewed (shown and settled)")
  $md.Add("")
  $md.Add("| Build | Time ms | Peak RAM MB | CPU ms | Helper idle MB | Helper after MB |")
  $md.Add("|---|---:|---:|---:|---:|---:|")
  foreach ($b in $Builds.Keys) {
    $md.Add("| $b | $(Median ($both | % { $_."${b}Ms" })) | $(Median ($both | % { $_."${b}MB" })) | $(Median ($both | % { $_."${b}Cpu" })) | $(Median ($fr | % { $_."${b}HelperIdle" })) | $(Median ($fr | % { $_."${b}HelperAfter" })) |")
  }
  if ($both.Count) {
    $faster = @($both | Where-Object { [double]$_.betaMs -lt [double]$_.stableMs }).Count
    $md.Add("")
    $md.Add("Beta faster on $faster of $($both.Count) files. Median per-file difference (beta minus stable): time $(Median ($both | % { [double]$_.betaMs - [double]$_.stableMs })) ms, peak RAM $(Median ($both | % { [double]$_.betaMB - [double]$_.stableMB })) MB, CPU $(Median ($both | % { [double]$_.betaCpu - [double]$_.stableCpu })) ms.")
    $md.Add("")
    $md.Add("## Biggest per-file time differences (|beta - stable| >= 15 ms and >= 20 %)")
    $md.Add("")
    $md.Add("| Set | File | Stable ms | Beta ms | Stable MB | Beta MB |")
    $md.Add("|---|---|---:|---:|---:|---:|")
    $big = @($both | Where-Object { $d = [double]$_.betaMs - [double]$_.stableMs; [math]::Abs($d) -ge 15 -and [math]::Abs($d) -ge 0.2 * [double]$_.stableMs } |
      Sort-Object { [math]::Abs([double]$_.betaMs - [double]$_.stableMs) } -Descending | Select-Object -First 15)
    foreach ($r in $big) { $md.Add("| $($r.Set) | $($r.File) | $($r.stableMs) | $($r.betaMs) | $($r.stableMB) | $($r.betaMB) |") }
    if (-not $big.Count) { $md.Add("| | (none) | | | | |") }
    $md.Add("")
    $md.Add("## By type (medians over comparable files)")
    $md.Add("")
    $md.Add("| Type | Files | Stable ms | Beta ms | Stable MB | Beta MB |")
    $md.Add("|---|---:|---:|---:|---:|---:|")
    foreach ($g in ($both | Group-Object Ext | Sort-Object Name)) {
      $md.Add("| $($g.Name) | $($g.Count) | $(Median ($g.Group | % { $_.stableMs })) | $(Median ($g.Group | % { $_.betaMs })) | $(Median ($g.Group | % { $_.stableMB })) | $(Median ($g.Group | % { $_.betaMB })) |")
    }
  }
  $md.Add("")
  $md.Add("## Failures and look-differences")
  $md.Add("")
  $bad = @($fr | Where-Object { $_.Comparable -ne "True" -or [double]$_.ShotDiff -ge 25 })
  if (-not $bad.Count) { $md.Add("None so far.") }
  foreach ($r in $bad) { $md.Add("- $($r.Set)\$($r.File): stable shown/settled $($r.stableOk), beta $($r.betaOk); final-frame difference $($r.ShotDiff) (0 = same, check shots\ if 25+)") }
  $md.Add("")
  $md.Add("Raw rows: runs.csv (one per measured run). Per-file medians: files.csv. Final frames: shots\.")
  $md | Set-Content -LiteralPath $summaryMd -Encoding UTF8
}

$note = "running"
try {
  Write-Summary "starting"
  $n = 0
  foreach ($entry in $order) {
    if (Test-Path -LiteralPath $stopFlag) { $note = "stopped on request"; break }
    $key = "$($entry.Set)|$($entry.File.Name)"
    if ($done.ContainsKey($key)) { $n++; continue }
    $n++
    Write-Host "`n[$n/$($order.Count)] $($entry.Set)\$($entry.File.Name)"
    $seq = if ($n % 2) { @("stable", "beta") } else { @("beta", "stable") }
    $r = @{}
    $r[$seq[0]] = One-Turn $seq[0] $entry "first"
    $r[$seq[1]] = One-Turn $seq[1] $entry "second"
    $bc = $r.beta.Container
    if ($bc -match 'false') { $containerSeen.false++ } elseif ($bc -match 'true') { $containerSeen.true++ } else { $containerSeen.missing++ }
    $ok = @{}
    foreach ($b in $Builds.Keys) { $ok[$b] = @($r[$b].Rows | Where-Object { $_.Shown -and $_.Settled }).Count -eq $Runs }
    $ta = Thumb $r.stable.Png; $tb = Thumb $r.beta.Png
    $frow = [ordered]@{ Set = $entry.Set; File = $entry.File.Name; Ext = $entry.File.Extension.TrimStart('.').ToLower(); SizeKB = [math]::Round($entry.File.Length / 1KB); First = $seq[0] }
    foreach ($b in $Builds.Keys) {
      $frow["${b}Ms"] = Median ($r[$b].Rows | % { $_.PreviewMs }); $frow["${b}MB"] = Median ($r[$b].Rows | % { $_.PeakPrivateMB })
      $frow["${b}Cpu"] = Median ($r[$b].Rows | % { $_.CpuMs }); $frow["${b}HelperIdle"] = $r[$b].HelperIdle; $frow["${b}HelperAfter"] = $r[$b].HelperAfter
      $frow["${b}Ok"] = $ok[$b]
    }
    $frow["betaContainer"] = $bc
    $frow["ShotDiff"] = ThumbDiff $ta $tb
    $frow["Comparable"] = $ok.stable -and $ok.beta
    [pscustomobject]$frow | Export-Csv -LiteralPath $filesCsv -Append -NoTypeInformation -Encoding UTF8
    Write-Summary "running"
    if ($containerSeen.false -gt 0) { $note = "STOPPED: beta logged container false"; Write-Host $note; break }
    if (($containerSeen.true + $containerSeen.false + $containerSeen.missing) -eq 3 -and $containerSeen.true -eq 0) { $note = "STOPPED: no container true in the first 3 beta files"; Write-Host $note; break }
  }
  if ($note -eq "running") { $note = "finished" }
} catch {
  $note = "stopped by error: $($_.Exception.Message)"
  Write-Host $note
  throw
} finally {
  Stop-QLiteAll
  Write-Summary $note
}

