Median of 1 runs. Time = from the Space press until the preview stops changing. CPU = all cores. RAM = peak private bytes of all the app's processes (qlite includes its Helper).

| File | Size | qlite time | qlite CPU | qlite RAM |
|---|---:|---:|---:|---:|
| flux.psd | 253 KB | 72 ms | 47 ms | 8 MB |
| NVIDIASans-Regular.woff2 | 28 KB | 40 ms | 0 ms | 6 MB |
| server.log.gz | 24 KB | 62 ms | 16 ms | 10 MB |
| skia-sample_1mp.dng | 85 KB | 35 ms | 16 ms | 7 MB |
| test.pfx | 2 KB | 35 ms | 16 ms | 7 MB |

Idle memory:
- qlite (Helper idle): 2.3 MB private
- qlite (just after the last preview (Helper + hidden Viewer)): 6.9 MB private
- qlite (6 s after the last preview): 2.9 MB private

```
Date:       2026-12-06 13:52
Windows:    Microsoft Windows 11 Home 10.0.26100 (build 26100)
CPU:        12th Gen Intel(R) Core(TM) i7-12700 (12 cores, 20 threads)
RAM:        63.7 GB
Disk:       WDC WD10EZEX-08WN4A1 (HDD, SATA) holding D:\qlite\bench\newformats-rerun\files
qlite:      D:\qlite\bench\newformats-rerun\qlite\qlite.exe 0.1.3 (sha256 13194C140B33)
Flick:      (not run)
PeekIt:     (not run)
Peek:       (not run)
Invoke:     Space (Space pressed in Explorer, one app running at a time)
QuickLook:   
QL plugins: (none)
Runs:       1 per file per app, after 1 warm-up; settle = no change for 1000 ms; timeout 20000 ms
```
