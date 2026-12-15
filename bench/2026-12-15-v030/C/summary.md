Median of 3 runs. Time = from the Space press until the preview stops changing. CPU = all cores. RAM = peak private bytes of all the app's processes (qlite includes its Helper).

| File | Size | Peek time | Peek CPU | Peek RAM | qlite time | qlite CPU | qlite RAM | QuickLook time | QuickLook CPU | QuickLook RAM |
|---|---:|---:|---:|---:|---:|---:|---:|---:|---:|---:|
| analysis.ipynb | 17 KB | 207 ms | 6,984 ms | 1,357 MB | 40 ms | 16 ms | 8 MB | 203 ms | 6,375 ms | 731 MB |
| book.epub | 24 KB | 125 ms | 6,641 ms | 1,360 MB | 41 ms | 125 ms | 8 MB | 249 ms | 6,406 ms | 732 MB |
| clip.flv | 2594 KB | 142 ms | 6,703 ms | 1,353 MB | 39 ms | 0 ms | 8 MB | 8,677 ms | 7,938 ms | 904 MB |
| clip.m2ts | 2760 KB | 9,065 ms | 7,313 ms | 1,383 MB | 8,892 ms | 4,047 ms | 110 MB | 8,433 ms | 8,359 ms | 880 MB |
| clip.mpg | 4392 KB | 154 ms | 6,813 ms | 1,357 MB | 8,217 ms | 3,703 ms | 62 MB | 8,585 ms | 8,063 ms | 840 MB |
| clip.ogv | 1295 KB | 150 ms | 6,750 ms | 1,356 MB | 37 ms | 0 ms | 6 MB | 8,347 ms | 7,828 ms | 804 MB |
| clip.ts | 2698 KB | 4,002 ms | 12,063 ms | 1,940 MB | 8,223 ms | 3,609 ms | 118 MB | 8,688 ms | 8,328 ms | 912 MB |
| Customers.sqlite | 76 KB | 132 ms | 6,734 ms | 1,961 MB | 36 ms | 0 ms | 6 MB | 247 ms | 6,625 ms | 812 MB |
| deck.odp | 26 KB | no preview |  |  | 44 ms | 16 ms | 7 MB | no preview |  |  |
| people.db | 863 KB | 125 ms | 6,859 ms | 1,789 MB | 43 ms | 0 ms | 7 MB | 274 ms | 6,750 ms | 811 MB |
| Quarterly review.pptx | 29 KB | 229 ms | 6,891 ms | 1,791 MB | 36 ms | 16 ms | 7 MB | 424 ms | 7,172 ms | 837 MB |
| random-disk.img | 64 KB | 145 ms | 6,828 ms | 1,790 MB | 38 ms | 16 ms | 7 MB | 266 ms | 6,797 ms | 812 MB |
| sample.cs | 0 KB | 208 ms | 7,125 ms | 1,747 MB | 36 ms | 0 ms | 7 MB | 199 ms | 6,875 ms | 818 MB |
| sample.diff | 32 KB | 257 ms | 7,109 ms | 1,740 MB | 38 ms | 16 ms | 7 MB | 209 ms | 6,875 ms | 822 MB |
| sample.ps1 | 0 KB | 209 ms | 7,125 ms | 1,742 MB | 35 ms | 0 ms | 7 MB | 205 ms | 6,828 ms | 822 MB |
| sample.py | 0 KB | 211 ms | 7,234 ms | 1,740 MB | 35 ms | 16 ms | 7 MB | 204 ms | 6,859 ms | 817 MB |
| sample.rs | 18 KB | 279 ms | 7,328 ms | 1,750 MB | 37 ms | 0 ms | 7 MB | 200 ms | 6,813 ms | 823 MB |
| sample.sql | 0 KB | 210 ms | 7,047 ms | 1,765 MB | 32 ms | 16 ms | 7 MB | 203 ms | 6,844 ms | 818 MB |
| sample.toml | 3 KB | 212 ms | 7,188 ms | 1,766 MB | 43 ms | 0 ms | 7 MB | 202 ms | 6,781 ms | 823 MB |
| sample.ts | 0 KB | 1,706 ms | 7,984 ms | 1,858 MB | 37 ms | 16 ms | 7 MB | 206 ms | 6,875 ms | 818 MB |
| sample.yaml | 0 KB | 205 ms | 7,125 ms | 1,816 MB | 37 ms | 0 ms | 7 MB | 188 ms | 6,844 ms | 824 MB |
| silent.aiff | 1378 KB | 162 ms | 6,875 ms | 1,743 MB | 55 ms | 16 ms | 7 MB | 322 ms | 6,969 ms | 867 MB |
| silent.ogg | 5 KB | 8,324 ms | 7,234 ms | 1,670 MB | 39 ms | 16 ms | 7 MB | 323 ms | 6,922 ms | 816 MB |
| silent.opus | 2 KB | 192 ms | 6,969 ms | 1,663 MB | 37 ms | 0 ms | 7 MB | 322 ms | 6,938 ms | 817 MB |
| Thumbs.db | 4 KB | 175 ms | 6,922 ms | 1,661 MB | 35 ms | 16 ms | 7 MB | 184 ms | 6,828 ms | 785 MB |
| ubuntu-24.04.3-live-server-amd64.iso.torrent | 246 KB | 221 ms | 7,000 ms | 1,660 MB | 38 ms | 0 ms | 7 MB | 349 ms | 7,047 ms | 783 MB |
| udf-small.iso | 562 KB | 233 ms | 6,984 ms | 1,661 MB | 38 ms | 16 ms | 7 MB | 249 ms | 6,906 ms | 773 MB |

Idle memory:
- qlite (Helper idle): 2.6 MB private
- qlite (just after the last preview (Helper + hidden Viewer)): 7.2 MB private
- qlite (6 s after the last preview): 3.4 MB private
- QuickLook (after start): 84 MB private
- QuickLook (after all previews): 176 MB private
- Peek (Peek process idle): 716.7 MB private
- Peek (PowerToys runner (not counted in previews)): 84.3 MB private
- Peek (Peek process after all previews): 1071.1 MB private

```
Date:       2026-12-15 17:15
Windows:    Microsoft Windows 11 Home 10.0.26100 (build 26100)
CPU:        12th Gen Intel(R) Core(TM) i7-12700 (12 cores, 20 threads)
RAM:        63.7 GB
Disk:       WDC WD10EZEX-08WN4A1 (HDD, SATA) holding <bench>\bench\corpus\C
qlite:      bench\v030-1215\qlite-0.3.0\qlite-0.3.0\qlite.exe 0.3.0 (sha256 A21B56F1DC9A)
Flick:      (not run)
PeekIt:     (not run)
Peek:       %USERPROFILE%\AppData\Local\PowerToys\WinUI3Apps\PowerToys.Peek.UI.exe 0.102.3290.0 (PowerToys 0.102.3290.0)
Invoke:     Space (Space pressed in Explorer, one app running at a time)
QuickLook:  %USERPROFILE%\AppData\Local\Programs\QuickLook\QuickLook.exe 4.5.0
QL plugins: (none)
Runs:       3 per file per app, after 1 warm-up; settle = no change for 1000 ms; timeout 20000 ms
```
