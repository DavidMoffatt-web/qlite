# qlite vs QuickLook and PowerToys Peek: preview speed and memory

All numbers come from one Windows 11 PC (Intel i7-12700, 64 GB, test files on a SATA hard disk). Each file was opened from File Explorer with the key a user would press, one previewer at a time, and every preview was checked by screenshot. Error messages, file-info cards and files shown as source text are marked and not counted. The [method](#how-it-was-measured) is further down.

The [newest run](#qlite-030-quicklook-and-peek-2026-12-15), on 2026-12-15, measured qlite 0.3.0, QuickLook 4.5.0 and PowerToys Peek 0.102 one after the other on all 174 files of the benchmark set. The sections after it are earlier runs, kept for comparison.

## qlite 0.3.0, QuickLook and Peek (2026-12-15)

All 174 files of the benchmark set (117 main, 30 newer formats of 2026-12-06, 27 newer types of
2026-12-09; listed with their SHA-256 in [bench/corpus/manifest.csv](bench/corpus/manifest.csv), and
checked against it before the run), 1 warm-up and 3 measured previews per file and app, with the
[method below](#how-it-was-measured). qlite was the 0.3.0 release zip, which runs every preview in a
Windows AppContainer. PowerToys was installed for the run and removed afterwards. The run took 66 minutes.

| | qlite 0.3.0 | QuickLook 4.5.0 | PowerToys Peek 0.102 |
|---|---:|---:|---:|
| Files with a real preview (of 174) | **160** | 154 | 136 |
| Median time from the key press to a finished preview | **39 ms** | 336 ms | 221 ms |
| Median peak RAM while previewing (private) | **9.9 MB** | 537 MB | 1.74 GB |
| Resident before the first preview (private) | **2.6 MB** | 85 MB | 69 MB + 84 MB PowerToys runner |
| Resident after the main set (private) | **3.5 MB** | 283 MB | 2.82 GB + runner |
| Same 126 files, all three real previews: median time / RAM | **39 ms / 10 MB** | 317 ms / 527 MB | 230 ms / 1.74 GB |

- Medians are over the files each app really previewed, less the 8 audio and video files. A playing
  clip only settles when it ends (8 to 9 s), so its time is playback, not loading.
- qlite was the fastest of the three on 124 of the 126 files all three previewed. The two others:
  `photo.heic` (Peek 144 ms, qlite 163 ms) and `skia-example_3_10bit.avif` (Peek 128 ms, qlite and
  QuickLook 216 ms). qlite used the least memory on all of them but `dl-3B_HEIC_SDR.heic` (1.46 GB,
  QuickLook 1.30 GB).
- Against the 2026-12-06 run of qlite with the same script and settings (41.5 ms, 9.1 MB on 127 files),
  the AppContainer costs no time and about 1 MB. The tar slowdown in the 0.2.1 run below is gone:
  `src.tar.bz2` 68 ms (0.2.1: 530 ms), `src.tar.xz` 38 ms.
- Peek's own process grew to 3.4 GB during the main set, and PowerToys stays running between sets, so
  its memory per file partly carries what it held from earlier previews.
- **CPU isn't reported for this run.** For QuickLook and Peek the script counted their resident
  process's CPU since it started (3.5 to 7 s on every file, rising through the run) instead of per
  preview. qlite's Viewer starts with each preview, so its median of 16 ms is right and matches earlier
  runs. The raw column is in the data.
- Not real previews ([bench/2026-12-15-v030/cards.txt](bench/2026-12-15-v030/cards.txt) has what each shot showed):
  - **qlite (14):** file cards for `dl-bricks.heif` (VVC-coded; the message wrongly asks to install
    the HEIF extensions), `dl-deep-data.xlsx` (the sample is truncated; qlite says so), `random-disk.img`,
    `Thumbs.db`, `blob.unknownext` and 5 audio/video files Windows can't play in a desktop program
    (flv, ogv, aiff, ogg, opus); source text for the 3 HTML pages and `readme-large.md`.
  - **QuickLook (20):** blank for `dl-bricks.heif` and `deck.odp`; errors for `dl-deep-data.xlsx`,
    `dl-drawing.docx`, `dl-o_kurs.doc` and `server.log.gz`; still loading `src.tar.bz2`; name/size or
    info cards for epub, sqlite, db, img, iso, apk, msi, exe and dll; raw bytes for `blob.unknownext`,
    `test.p7b`, `Thumbs.db` and the torrent.
  - **Peek (38):** a name/size card for 37 files, among them all 3 `.msg` mails, the 100 MB+ csv/tsv
    and the 20 MB+ logs, fonts it doesn't know, exe/dll/msi, certificates, tar.bz2/xz, epub, iso and img;
    a blank page for `deck.odp`. Its fastest times are these cards.

Every file, per app: [A](bench/2026-12-15-v030/A/summary.md) (main set),
[B](bench/2026-12-15-v030/B/summary.md) (newer formats), [C](bench/2026-12-15-v030/C/summary.md)
(newer types). Every run: `runs.csv` in the same folders; resident memory: `idle.csv`.

## qlite 0.2.1 and the 0.2.2 beta (2026-12-15)

A qlite-only run on the same PC: all 174 files of the benchmark set (117 main, 30 newer formats of
2026-12-06, 27 newer types of 2026-12-09; listed with their SHA-256 in
[bench/corpus/manifest.csv](bench/corpus/manifest.csv)), 1 warm-up and 3 measured previews each. The
0.2.1 release and the 0.2.2-beta.142 build ran back to back on every file, alternating which went
first. In the beta every preview ran in a Windows AppContainer (its debug log said so for all 174).

| | qlite 0.2.1 | qlite 0.2.2-beta.142 | qlite 0.1.8 (2026-12-09) |
|---|---:|---:|---:|
| Median time, 165 files that aren't audio or video | **42 ms** | 44 ms | 39 ms |
| Median peak RAM, same files (private) | **6.0 MB** | 6.2 MB | 8.6 MB |
| Median CPU per preview | 16 ms | 16 ms | 16 ms |
| Helper resident before → after (private) | 2.5 → 3.2 MB | 2.7 → 3.4 MB | 2.3 → 2.9 MB |

- The method differs from the 0.1.8 run in two ways: each build's Helper was started afresh for every
  file, and both builds ran with debug logging on (to confirm the container). A fresh Helper means no
  Viewer kept from the file before, which explains most of the lower peak RAM, and the first decode in
  a new process (HEIC, WebP) costs more time. So the 0.1.8 column is a guide, not a like-for-like result.
- 0.2.1 and the beta, measured the same way, are level: the beta was faster on 80 of 174 files, with a
  median per-file difference of +0.3 ms and +0.1 MB.
- Slower on the beta in every run: `photo-large.bmp` (91 → 117 ms) and `dl-bricks.heif` (about 195 →
  258 ms, +3 MB).
- Slower in both 0.2.1 and the beta than in 0.1.8, by far more than the method explains: compressed tar
  archives. `src.tar.bz2` 71 → 530 ms, `src.tar.xz` 40 → 137 ms, `src.tar.gz` and `src.tar` 41 → 66-71 ms.
  qlite now reads the whole archive before showing the folder tree; a fix is in progress.
- The 45-megapixel HEIC took 958 ms and 1.44 GB (0.1.8: 650 ms, same memory).
- This run wasn't checked by screenshot for file cards, so the five audio formats Windows can't play
  (flv, ogv, aiff, ogg, opus) and the four playing clips are left out of the medians.

Data: [bench/2026-12-15-beta-vs-stable](bench/2026-12-15-beta-vs-stable/).

## What changed in 0.1.8

Compared with qlite 0.1.3 on the same files:

- qlite was faster on 90 of the 117 files, with a median of 37.5 ms against 42.4 ms. On the 30 [newer formats of 2026-12-06](#new-file-types-2026-12-06-one-file-each) the median went from 56 to 44 ms, and 23 of 29 files got faster.
- All seven WebP samples preview now, at a median of 43 ms and about 9 MB. In the 12-06 run they all failed.
- HEIC needs about a third less memory. `photo.heic` took 155 ms and 258 MB (was 210 ms and 369 MB). The 45-megapixel `dl-3B_HEIC_SDR.heic` took 650 ms and 1.44 GB (was 715 ms and 2.2 GB). QuickLook needed 1.3 GB for that photo, so it's still the one file where qlite uses more memory. Peek was faster than 0.1.3 on both HEIC photos; it isn't faster than 0.1.8 on any file.
- Peak private RAM per file moved up or down by 1 to 4 MB. A back-to-back check of 0.1.7 and the 0.1.8 build on 15 of the files gave the same private bytes to within 0.5 MB, so the build isn't the cause. qlite reuses its Viewer between previews, and what the Viewer holds before a preview depends on what was opened before it; the rebuilt folder has different files in a different order. In the same check, the 0.1.8 build's peak working set was about 5 MB lower than 0.1.7's on every file.
- Two real costs since 0.1.3 showed up when each release was measured on the same files. Since 0.1.4 every qlite process loads four more Windows DLLs at start (for program signatures, certificates and WOFF2 fonts), which costs about 0.15 MB private and 0.8 MB working set. A single-file `.gz` takes about 4 MB more, because qlite now unpacks it and shows the text instead of listing it.
- `sales-small.xlsx` reads 59 ms against 33 ms. The sheet now repaints when the rest of its rows arrive, so the scroll bar is right without scrolling, and the bench counts that repaint as the end of the preview. The first rows appear as fast as before.

## Newer file types (2026-12-09)

27 files, one per type, in all three apps: code and config files, a Jupyter notebook, SQLite databases, an epub, OpenDocument slides, a PowerPoint deck, disc images, a torrent, `Thumbs.db`, and audio and video files. One warm-up and 3 measured previews each.

| | qlite 0.1.8 | QuickLook 4.5 | PowerToys Peek 0.102 |
|---|---:|---:|---:|
| Files where the content was shown (of 27) | **20** | 18 | 12 |
| Median time, files with content that aren't audio or video | **38 ms** (17 files) | 208 ms (10) | 204 ms (10) |
| Median peak RAM over all 27 files (private) | **6.9 MB** | 312 MB | 742 MB |
| Resident before → after (private) | **2.3 → 3.0 MB** | not recorded | 336 → 593 MB + 84 MB runner |

- Audio and video are where qlite is behind. It shows only a file card for flv, ogv, aiff, ogg and opus, because Windows can't play them without extra Media Foundation extensions and qlite brings no codecs of its own. QuickLook plays all five; Peek plays the ogg. qlite does play the MPEG-2 clips (m2ts, mpg, ts), at 60 to 115 MB, against 290 to 370 MB in QuickLook and about 530 MB in Peek.
- Times for clips that play measure the clip, not the app: the window only stops changing when the 8-second clip ends.
- `random-disk.img` (random bytes, no file system) and `Thumbs.db` (no pictures inside) have nothing to preview. qlite and Peek show a file card for both; QuickLook shows an info card or raw bytes.
- QuickLook showed an info card for the epub, both SQLite files and both disc images, raw bytes for the torrent, the notebook as JSON source, and a blank page for the odp.
- Peek showed an info card for the epub, the torrent, the disc images and five of the audio and video files, only the table names for the SQLite files, the notebook as JSON source, `clip.ts` as text, and a blank page for the odp.

Time · peak private RAM per file (median of 3):

| File | Size | qlite | QuickLook 4.5 | PowerToys Peek |
|---|---:|---|---|---|
| analysis.ipynb | 17 KB | 35 ms · 7.4 MB | JSON source · 230 ms | JSON source · 204 ms |
| book.epub | 24 KB | 44 ms · 8.1 MB | info card · 268 ms | info card · 111 ms |
| clip.flv | 2.5 MB | file card · 36 ms | plays · 8.68 s · 355 MB | info card · 116 ms |
| clip.m2ts | 2.7 MB | plays · 8.89 s · 112 MB | plays · 8.48 s · 339 MB | plays · 9.02 s · 529 MB |
| clip.mpg | 4.3 MB | plays · 8.25 s · 62 MB | plays · 8.59 s · 293 MB | info card · 132 ms |
| clip.ogv | 1.3 MB | file card · 35 ms | plays · 8.38 s · 259 MB | info card · 150 ms |
| clip.ts | 2.6 MB | plays · 8.22 s · 115 MB | plays · 8.59 s · 369 MB | shown as text · 4.10 s |
| Customers.sqlite | 76 KB | 32 ms · 5.2 MB | info card · 236 ms | table names only · 71 ms |
| deck.odp | 26 KB | 40 ms · 9.7 MB | blank page | blank page |
| people.db | 863 KB | 38 ms · 6.2 MB | info card · 275 ms | table names only · 72 ms |
| Quarterly review.pptx | 29 KB | 34 ms · 6.5 MB | 473 ms · 347 MB | 198 ms · 798 MB |
| random-disk.img | 64 KB | file card · 52 ms | info card · 244 ms | info card · 104 ms |
| sample.cs | < 1 KB | 39 ms · 6.5 MB | 206 ms · 312 MB | 204 ms · 724 MB |
| sample.diff | 32 KB | 50 ms · 6.4 MB | 241 ms · 317 MB | 227 ms · 734 MB |
| sample.ps1 | < 1 KB | 44 ms · 6.4 MB | 200 ms · 308 MB | 204 ms · 743 MB |
| sample.py | < 1 KB | 41 ms · 6.4 MB | 191 ms · 310 MB | 228 ms · 742 MB |
| sample.rs | 18 KB | 43 ms · 6.4 MB | 187 ms · 319 MB | 216 ms · 763 MB |
| sample.sql | < 1 KB | 37 ms · 6.4 MB | 195 ms · 316 MB | 199 ms · 769 MB |
| sample.toml | 3 KB | 35 ms · 6.9 MB | 237 ms · 314 MB | 189 ms · 772 MB |
| sample.ts | < 1 KB | 36 ms · 6.9 MB | 222 ms · 312 MB | 556 ms · 886 MB |
| sample.yaml | < 1 KB | 37 ms · 6.9 MB | 210 ms · 314 MB | 202 ms · 820 MB |
| silent.aiff | 1.3 MB | file card · 41 ms | plays · 332 ms · 358 MB | info card · 110 ms |
| silent.ogg | 5 KB | file card · 39 ms | plays · 351 ms · 312 MB | plays · 8.27 s · 680 MB |
| silent.opus | 2 KB | file card · 37 ms | plays · 1.31 s · 318 MB | info card · 111 ms |
| Thumbs.db | 4 KB | file card · 61 ms | raw bytes · 196 ms | info card · 93 ms |
| ubuntu-24.04.3-…iso.torrent | 246 KB | 38 ms · 7.4 MB | raw bytes · 334 ms | info card · 108 ms |
| udf-small.iso | 562 KB | 34 ms · 7.4 MB | info card · 243 ms | info card · 108 ms |

## qlite by file type, 0.1.8 vs 0.1.3

Median time · median peak private RAM over the files of each type, against qlite 0.1.3 in the 2026-12-06 runs. Types with one file come from the newer-formats set. For QuickLook and Peek on these files, see the [2026-12-06 tables](#results-by-file-type).

| Type | Files | 0.1.8 | 0.1.3 |
|---|---:|---|---|
| 7z | 1 | 58 ms · 14.2 MB | 73 ms · 13.7 MB |
| apk | 1 | 39 ms · 6.5 MB | 50 ms · 6.0 MB |
| avif | 1 | 221 ms · 30 MB ¹ | – |
| bmp | 3 | 46 ms · 10.7 MB | 63 ms · 8.7 MB |
| bz2 | 1 | 71 ms · 13.2 MB | 217 ms · 12.8 MB |
| cer | 1 | 39 ms · 9.0 MB | 50 ms · 9.2 MB |
| csv | 3 | 35 ms · 6.3 MB | 42 ms · 10.1 MB |
| dll | 1 | 69 ms · 10.4 MB | 60 ms · 9.5 MB |
| dng | 1 | 35 ms · 7.0 MB | 34 ms · 6.8 MB |
| doc | 6 | 34 ms · 8.6 MB | 49 ms · 8.7 MB |
| docx | 5 | 40 ms · 9.4 MB | 50 ms · 8.7 MB |
| emf | 1 | 41 ms · 12.6 MB | 45 ms · 9.7 MB |
| eml | 3 | 52 ms · 6.3 MB | 43 ms · 10.5 MB |
| exe | 1 | 37 ms · 9.9 MB | 56 ms · 8.8 MB |
| gif | 3 | 56 ms · 11.2 MB | 60 ms · 8.7 MB |
| gz | 2 | 42 ms · 11.8 MB | 55 ms · 9.5 MB |
| heic | 2 | 403 ms · 850 MB | 462 ms · 1.28 GB |
| heif | 1 | info card (VVC) | info card (VVC) |
| html | 3 | source text | source text |
| ico | 1 | 40 ms · 7.6 MB | 51 ms · 7.2 MB |
| ics | 3 | 35 ms · 6.4 MB | 36 ms · 8.4 MB |
| ini | 3 | 50 ms · 10.0 MB | 37 ms · 7.8 MB |
| jar | 1 | 39 ms · 9.8 MB | 64 ms · 8.5 MB |
| jpg | 3 | 46 ms · 10.7 MB | 48 ms · 8.7 MB |
| json | 3 | 35 ms · 6.6 MB | 40 ms · 7.7 MB |
| jxr | 1 | 146 ms · 18.4 MB | 233 ms · 19.6 MB |
| log | 3 | 52 ms · 10.0 MB | 39 ms · 7.9 MB |
| md | 3 | 36 ms · 7.9 MB | 39 ms · 6.0 MB |
| msg | 3 | 53 ms · 10.3 MB | 59 ms · 10.6 MB |
| msi | 1 | 40 ms · 7.8 MB | 54 ms · 7.5 MB |
| ods | 2 | 54 ms · 12.6 MB | 61 ms · 12.7 MB |
| odt | 2 | 39 ms · 8.9 MB | 46 ms · 7.4 MB |
| otf | 1 | 49 ms · 8.6 MB | 66 ms · 8.1 MB |
| p7b | 1 | 41 ms · 9.0 MB | 62 ms · 9.2 MB |
| pdf | 3 | 35 ms · 10.7 MB | 41 ms · 10.4 MB |
| pem | 1 | 40 ms · 9.0 MB | 49 ms · 9.2 MB |
| pfx | 1 | 35 ms · 9.0 MB | 35 ms · 6.9 MB |
| png | 3 | 53 ms · 11.2 MB | 65 ms · 9.0 MB |
| ppt | 5 | 32 ms · 6.2 MB | 38 ms · 7.9 MB |
| pptx | 5 | 55 ms · 8.4 MB | 75 ms · 9.4 MB |
| psd | 1 | 81 ms · 10.9 MB | 72 ms · 7.9 MB |
| py | 3 | 34 ms · 10.0 MB | 36 ms · 7.8 MB |
| rar | 1 | 43 ms · 8.4 MB | 54 ms · 7.5 MB |
| rs | 3 | 36 ms · 6.2 MB | 41 ms · 10.2 MB |
| rtf | 3 | 51 ms · 8.4 MB | 41 ms · 7.5 MB |
| svg | 1 | 66 ms · 8.9 MB | 106 ms · 9.0 MB |
| tar | 1 | 41 ms · 9.3 MB | 62 ms · 9.4 MB |
| tif | 3 | 124 ms · 14.1 MB | 124 ms · 12.8 MB |
| tsv | 3 | 35 ms · 6.3 MB | 42 ms · 10.1 MB |
| ttc | 1 | 55 ms · 6.2 MB | 55 ms · 5.9 MB |
| ttf | 1 | 55 ms · 5.8 MB | 56 ms · 5.5 MB |
| txt | 3 | 34 ms · 6.1 MB | 38 ms · 10.5 MB |
| unknownext | 1 | file card | file card |
| vcf | 3 | 36 ms · 6.9 MB | 41 ms · 8.1 MB |
| webp | 7 | 43 ms · 9.2 MB | error |
| woff | 1 | 49 ms · 6.2 MB | 62 ms · 6.0 MB |
| woff2 | 1 | 46 ms · 8.8 MB | 40 ms · 5.9 MB |
| xls | 4 | 50 ms · 9.0 MB | 54 ms · 10.7 MB |
| xlsb | 2 | 37 ms · 11.7 MB | 38 ms · 10.9 MB |
| xlsx | 5 | 44 ms · 9.1 MB | 50 ms · 9.6 MB |
| xml | 3 | 37 ms · 6.2 MB | 36 ms · 7.7 MB |
| xz | 1 | 40 ms · 17.4 MB | 60 ms · 17.5 MB |
| yaml | 3 | 34 ms · 6.4 MB | 39 ms · 7.7 MB |
| zip | 2 | 42 ms · 5.3 MB | 37 ms · 5.2 MB |
| (no extension) | 1 | 46 ms · 10.0 MB | 57 ms · 8.8 MB |

¹ The 12-06 AVIF sample has no public copy, so this run used Skia's `example_3_10bit.avif` instead.

## Where qlite is weaker

**HEIC memory.** qlite decodes HEIC in a short-lived helper process with Windows' HEVC decoder. The 45-megapixel sample still peaks at 1.44 GB, more than QuickLook's 1.3 GB; the 12-megapixel `photo.heic` takes 258 MB. The helper is capped at 1.5 GB (a photo that would need more shows its embedded thumbnail) and its memory is freed as soon as the decode ends.

**Audio and video.** qlite uses the codecs Windows has. Without the extra extensions from the Microsoft Store, flv, ogv, aiff, ogg and opus files get a file card. A playing video takes 60 to 115 MB.

**Source instead of a rendered page.** HTML files and large Markdown files (`readme-large.md`, 661 KB) are shown as text.

**Office fidelity.** qlite draws Office files itself, so some things are missing that QuickLook and Peek (which use Office's preview handlers) show: slide graphics in `.ppt`, some pictures in Word and Excel. The [earlier run](#where-qlite-is-weaker-2) lists them file by file.

**HEIF with VVC.** `dl-bricks.heif` is VVC-coded, and Windows has no decoder for it.

## Files (2026-12-09)

- [`bench/2026-12-09/summary.csv`](bench/2026-12-09/summary.csv): medians per file for all three sets, with the 0.1.3 numbers beside qlite's.
- [`bench/2026-12-09/runs.csv`](bench/2026-12-09/runs.csv): every measured preview.
- `bench/2026-12-09/idle-*.csv`: resident memory before and after each run.
- [`bench/2026-12-09/SOURCES.txt`](bench/2026-12-09/SOURCES.txt): where each downloaded sample came from.
- [`bench/2026-12-09/system.txt`](bench/2026-12-09/system.txt): the PC, the builds and the settings.

## How it was measured

Both runs used [`dist/compare-quicklook.ps1`](dist/compare-quicklook.ps1) with `-Invoke Space -Runs 3 -StableMs 1000 -PauseMs 150` (plus `-Peek` for Peek):

- An Explorer window is opened on the test folder. For each file the script selects it, presses the app's key, waits until the preview has settled, then closes it (the same key for qlite and QuickLook, Esc for Peek). Each app's own keyboard hook, Explorer lookup and resident process are in the time.
- Only one app runs at a time; the others are stopped. PowerToys 0.102.3290 was installed with its default settings for the Peek part and removed afterwards; Peek's process was started fresh for the run.
- **Time**: from the key press until the preview window stops changing on screen. *Settled* means 1 s with no visible change, and the time reported is the last change. A check on the eight slowest file types gave the same times with 1 s and 1.5 s; 0.5 s made QuickLook look slower, because the next preview started while it was still closing the last one. A window of one flat colour never counts as finished.
- **RAM**: the highest total private bytes of the app's processes while the preview was open: qlite's Helper and Viewer (and its HEIC decoder); QuickLook.exe and the Office and preview-handler processes it starts; `PowerToys.Peek.UI.exe`, its WebView2 children and the preview-handler processes it starts. The PowerToys runner, which owns Peek's shortcut and runs PowerToys' other tools, is listed separately and not added. A helper that was already running counts only with its growth.
- **CPU**: user and kernel time of the same processes, all cores. Windows counts CPU in 15.6 ms ticks, so small values are coarse.
- One discarded warm-up preview per file and app, so every app reads the file from the OS cache, then 3 measured previews. Medians are reported.

**Things that went wrong and how they were handled.** In the first QuickLook pass, the hidden Word that serves Office's preview handler showed a "Cannot find the proofing tools for Russian" box (two samples are in Russian), and the script timed that box instead of QuickLook's preview. That pass was thrown away and QuickLook was run again with a watcher that closes such boxes; it did not fire. The script now never takes a helper process's window for the preview. ¹ `dl-saut_page.docx` is an almost white page, which the script reads as a still-loading window, so qlite's time on it is not counted (its screenshot shows the page).

## System

| | |
|---|---|
| Windows | Windows 11 Home 24H2, build 26100 |
| CPU | Intel Core i7-12700 (12 cores, 20 threads) |
| RAM | 64 GB |
| Disk holding the files | 1 TB SATA HDD (7200 rpm) |
| qlite | 2026-12-09: a test build of the 0.1.8 changes (exe sha256 9C486F8EEB87…). 2026-12-06: 0.1.3 plus the arrow-key and hidden-Viewer changes that ship in 0.1.4 (exe sha256 3584ED9E1836…) |
| QuickLook | 4.5.0, no plugins |
| PowerToys | 0.102.3290, per-user install, default settings (Peek on Ctrl+Space) |
| Microsoft Office | Microsoft 365 (QuickLook's and Peek's Office previews use it) |

<a id="full-run-2026-12-06"></a>
## Full run of 2026-12-06

Measured on one Windows 11 PC on 2026-12-06 over 127 files of 37 types (generated small, medium and large files up to 300 MB, plus 28 public real-world samples). Each file was opened from File Explorer with the key a user would press (Space for qlite and QuickLook, Ctrl+Space for Peek), one previewer at a time. Every preview was checked by screenshot; error messages, file-info cards and files shown as source text are marked and not counted.

| | qlite 0.1.3+ | QuickLook 4.5 | PowerToys Peek 0.102 |
|---|---:|---:|---:|
| Files with a real preview (of 127) | 114 | 122 | 108 |
| Median time from the key press to a finished preview | **42 ms** | 377 ms | 233 ms |
| Median peak RAM while previewing (private) | **9 MB** | 354 MB | 1.25 GB |
| Median CPU per preview | **16 ms** | 922 ms | 578 ms |
| Resident before the first preview (private) | **2.2 MB** | 85 MB | 252 MB + 85 MB PowerToys runner |
| Resident after all the previews (private) | **2.2 MB** | 313 MB | 2.07 GB + runner |

Each median is over the files that app previewed.

- **Against QuickLook:** qlite was faster on all 110 files both previewed (at least 1.6×, usually 5 to 15×) and used less memory on 109 of them. The exception is the 45-megapixel HDR HEIC sample, where qlite peaked at 2.2 GB and QuickLook at 1.3 GB (0.1.4 caps that decode at 1.5 GB; see [HEIC memory](#where-qlite-is-weaker-1)).
- **Against Peek:** qlite was faster on 94 of the 96 files both previewed and used less memory on all 96. Peek was faster on two HEIC photos (147 vs 180 ms and 179 vs 210 ms).
- **QuickLook against Peek:** Peek was faster on 70 of the 108 files both previewed (images, PowerPoint, Excel, Markdown, HTML, big CSV), QuickLook on 38 (plain text and code, PDF, Word). QuickLook used less memory on all 108. Peek's own process started at 252 MB, passed 1 GB within about 60 previews and still held 2.07 GB after the run.

**One thing that helps qlite here.** When a preview closes, qlite keeps its Viewer process hidden for 5 seconds and reuses it for the next key press. In this run each press came well inside those 5 seconds, so these are the numbers of someone flicking through files. The first preview after a pause starts a fresh Viewer, which another bench on the same PC put at about 20 ms more (Space to first pixel, 31.7 ms with a fresh Viewer, 11.1 ms when reused). Across the 381 qlite previews the Helper plus the hidden Viewer stayed between 5 and 11 MB before each preview, with no upward trend; the Helper alone was back at 2.2 MB afterwards.

Where qlite was weaker in that run is listed [below](#where-qlite-is-weaker-1): HEIC memory, WebP in this build (fixed in 0.1.4), HTML shown as source, and Office fidelity.

### Results by file type

Median time to a finished preview · median peak private RAM, over the files of each type that the app really previewed. Where an app previewed only some files of a type, the count is shown; where it previewed none, what it showed instead. Peek's RAM includes its own process, which grew from 252 MB to about 2 GB during the run, so files previewed later in the run look heavier for Peek.

| Type | Files | qlite | QuickLook 4.5 | PowerToys Peek |
|---|---:|---|---|---|
| bmp | 3 | 63 ms · 9 MB | 231 ms · 472 MB | 127 ms · 2.45 GB |
| csv | 3 | 42 ms · 10 MB | 629 ms · 339 MB | 1.10 s · 1.22 GB (2 of 3) |
| doc | 6 | 49 ms · 9 MB | 323 ms · 333 MB | 420 ms · 1.16 GB |
| docx | 6 | 42 ms · 10 MB (5 of 6) | 357 ms · 338 MB | 461 ms · 1.11 GB |
| eml | 5 | 43 ms · 10 MB | 724 ms · 521 MB (4 of 5) | source text |
| gif | 3 | 60 ms · 9 MB | 275 ms · 396 MB | 147 ms · 2.65 GB |
| heic | 2 | 462 ms · 1.28 GB | 1.60 s · 941 MB | 482 ms · 2.38 GB |
| heif | 1 | info card | blank | info card |
| html | 3 | source text | 774 ms · 530 MB | 180 ms · 971 MB |
| ics | 3 | 36 ms · 8 MB | 190 ms · 222 MB | 201 ms · 534 MB |
| ini | 3 | 37 ms · 8 MB | 223 ms · 367 MB | 263 ms · 2.18 GB |
| jpg | 5 | 50 ms · 9 MB | 271 ms · 641 MB | 111 ms · 1.73 GB |
| json | 3 | 40 ms · 8 MB | 207 ms · 273 MB | 311 ms · 1.24 GB (2 of 3) |
| log | 3 | 39 ms · 8 MB | 535 ms · 400 MB | 233 ms · 2.12 GB (1 of 3) |
| md | 3 | 39 ms · 6 MB (2 of 3) | 813 ms · 573 MB | 107 ms · 1.32 GB |
| msg | 5 | 59 ms · 11 MB | 772 ms · 495 MB (3 of 5) | info card |
| ods | 2 | 61 ms · 13 MB | 633 ms · 376 MB | 324 ms · 1.23 GB |
| odt | 2 | 46 ms · 7 MB | 575 ms · 353 MB | 703 ms · 1.23 GB |
| pdf | 4 | 46 ms · 12 MB | 308 ms · 362 MB | 855 ms · 1.13 GB |
| png | 4 | 62 ms · 9 MB | 268 ms · 507 MB | 134 ms · 1.72 GB |
| ppt | 5 | 38 ms · 8 MB | 515 ms · 337 MB | 231 ms · 1.12 GB |
| pptx | 5 | 75 ms · 9 MB | 477 ms · 351 MB | 230 ms · 1.12 GB |
| py | 3 | 36 ms · 8 MB | 228 ms · 366 MB | 292 ms · 2.18 GB |
| rs | 3 | 41 ms · 10 MB | 202 ms · 341 MB | 311 ms · 1.54 GB |
| rtf | 3 | 41 ms · 8 MB | 218 ms · 345 MB | 481 ms · 1.32 GB |
| tif | 3 | 124 ms · 13 MB | 372 ms · 429 MB | 169 ms · 2.21 GB |
| tsv | 3 | 42 ms · 10 MB | 568 ms · 336 MB | 1.06 s · 1.08 GB (2 of 3) |
| txt | 4 | 37 ms · 10 MB | 215 ms · 336 MB | 1.70 s · 1.28 GB (3 of 4) |
| vcf | 3 | 41 ms · 8 MB | 188 ms · 225 MB | 206 ms · 701 MB |
| webp | 7 | error | 186 ms · 321 MB | 92 ms · 1.12 GB |
| xls | 4 | 54 ms · 11 MB | 640 ms · 376 MB | 360 ms · 1.20 GB |
| xlsb | 2 | 38 ms · 11 MB | 537 ms · 369 MB | 239 ms · 1.21 GB |
| xlsx | 5 | 54 ms · 10 MB (4 of 5) | 560 ms · 362 MB (4 of 5) | 267 ms · 1.17 GB (4 of 5) |
| xml | 3 | 36 ms · 8 MB | 266 ms · 278 MB | 282 ms · 1.29 GB (2 of 3) |
| yaml | 3 | 39 ms · 8 MB | 190 ms · 227 MB | 246 ms · 736 MB |
| zip | 2 | 37 ms · 5 MB | 223 ms · 185 MB | 153 ms · 295 MB |

### New file types (2026-12-06, one file each)

A shorter run over the formats added after 0.1.3: archives, text with an unknown or no extension, more picture formats, fonts, programs and certificates. 30 files, one per type, with 1 discarded warm-up and 1 measured preview per app; same script, PC and settings as above (`-Runs 1`). qlite build: main plus the picture-format and font, program and certificate changes.

| | qlite | QuickLook 4.5 | PowerToys Peek |
|---|---:|---:|---:|
| Files with a useful preview (of 30) | **29** | 23 | 14 |
| Median time to a finished preview | **57 ms** | 408 ms | 197 ms |
| Median peak RAM while previewing (private) | **9 MB** | 209 MB | 365 MB |
| Resident before → after (private) | **2.3 → 3.0 MB** | 85 → 191 MB | 70 → 490 MB + 83 MB runner |

- **Against QuickLook:** qlite was faster and used less memory on all 23 files both previewed. QuickLook showed "Preview failed" for rar and every tar, and raw bytes for p7b.
- **Against Peek:** qlite was faster on 13 of the 14 files both previewed (Peek was faster on the AVIF picture, 138 vs 314 ms) and used less memory on all 14. Peek showed an info card for programs, certificates, woff fonts, EMF, PSD and some archives.
- *Useful* means the content itself: the picture, the font's samples, the archive's file list, or the program's or certificate's details. A plain name/size/date card, raw bytes and errors don't count.

Time · peak private RAM per file (one measured preview):

| File | Size | qlite | QuickLook 4.5 | PowerToys Peek |
|---|---:|---|---|---|
| arial.ttf | 1021 KB | 56 ms · 6 MB | 1.26 s · 351 MB | 198 ms · 276 MB |
| cambria.ttc | 1.7 MB | 55 ms · 6 MB | 1.22 s · 373 MB | 209 ms · 283 MB |
| MaterialIcons-Regular.otf | 1.6 MB | 66 ms · 8 MB | 1.13 s · 377 MB | 196 ms · 351 MB |
| citrix-font.woff | 39 KB | 62 ms · 6 MB | 1.21 s · 361 MB | info card · 182 ms |
| NVIDIASans-Regular.woff2 | 28 KB | 40 ms · 6 MB ³ | 1.14 s · 372 MB | info card · 197 ms |
| article-image.avif | 22 KB | 314 ms · 19 MB | 353 ms · 175 MB | 138 ms · 281 MB |
| photo.jxr | 493 KB | 233 ms · 20 MB | 658 ms · 284 MB | 255 ms · 368 MB |
| git-for-windows.ico | 88 KB | 51 ms · 7 MB | 327 ms · 186 MB | 162 ms · 348 MB |
| diagram.svg | 1 KB | 106 ms · 9 MB | 1.10 s · 357 MB | 157 ms · 346 MB |
| drawing.emf | 2 KB | 45 ms · 10 MB | 263 ms · 194 MB | info card · 196 ms |
| flux.psd | 253 KB | 72 ms · 8 MB ³ | 408 ms · 209 MB | info card · 182 ms |
| skia-sample_1mp.dng | 85 KB | 35 ms · 7 MB ³ | 312 ms · 207 MB | 142 ms · 449 MB |
| src.7z | 288 KB | 73 ms · 14 MB | 1.25 s · 270 MB | 352 ms · 534 MB |
| many.rar | 1.4 MB | 54 ms · 8 MB | error · 413 ms | info card · 230 ms |
| src.tar | 53.1 MB | 62 ms · 9 MB | error · 1.30 s | 491 ms · 535 MB |
| src.tar.gz | 929 KB | 49 ms · 10 MB | error · 340 ms | 591 ms · 532 MB |
| src.tar.xz | 541 KB | 60 ms · 18 MB | error · 425 ms | info card · 203 ms |
| src.tar.bz2 | 656 KB | 217 ms · 13 MB | error · 448 ms | info card · 178 ms |
| server.log.gz | 24 KB | 62 ms · 10 MB ³ | 330 ms · 199 MB | 192 ms · 442 MB |
| plugin.jar | < 1 KB | 64 ms · 8 MB | 325 ms · 198 MB | 141 ms · 363 MB |
| demo.apk | < 1 KB | 50 ms · 6 MB | 332 ms · 182 MB | info card · 195 ms |
| README | < 1 KB | 57 ms · 9 MB | 378 ms · 206 MB | 297 ms · 451 MB |
| blob.unknownext | 4 KB | info card · 53 ms | raw bytes · 411 ms | info card · 218 ms |
| pwsh.exe | 294 KB | 56 ms · 9 MB | 385 ms · 196 MB | info card · 188 ms |
| shell32.dll | 7.7 MB | 60 ms · 10 MB | 370 ms · 199 MB | info card · 202 ms |
| installer.msi | 140 KB | 54 ms · 8 MB | 391 ms · 188 MB | info card · 215 ms |
| test.cer | 1 KB | 50 ms · 9 MB | 418 ms · 227 MB | info card · 195 ms |
| test.pem | 1 KB | 49 ms · 9 MB | 435 ms · 233 MB | raw text · 300 ms |
| test.p7b | 1 KB | 62 ms · 9 MB | raw bytes · 281 ms | info card · 187 ms |
| test.pfx | 2 KB | 35 ms · 7 MB ³ | 439 ms · 229 MB | info card · 182 ms |
³ The first run found five qlite bugs: a blank PSD composite with no fallback to the layers, a WOFF2 font Windows refused, a PFX with an empty password called locked, a single-file `.gz` listed instead of shown as text, and a DNG shown at its small embedded size. After the fixes, those five files were rerun in qlite alone on the same PC (main 2e6ad4d); their rows show the rerun. QuickLook and Peek were not rerun. The only file qlite still shows no content for is a 4 KB block of binary data with an unknown extension, where it shows a file card on purpose. Files: [`bench/2026-12-06-newformats/`](bench/2026-12-06-newformats/) (`report.md`, CSVs, `SOURCES.md` with where each file came from, screenshots) and [`bench/2026-12-06-newformats-rerun/`](bench/2026-12-06-newformats-rerun/) (the rerun).

### Every file

Median time · median peak private RAM of 3 previews.

| File | Size | qlite | QuickLook 4.5 | PowerToys Peek |
|---|---:|---|---|---|
| archive-medium.zip | 5.0 MB | 37 ms · 5 MB | 243 ms · 186 MB | 177 ms · 295 MB |
| archive-small.zip | 242 KB | 38 ms · 5 MB | 204 ms · 185 MB | 130 ms · 295 MB |
| big-rtf-body.msg | 1.3 MB | 59 ms · 14 MB | info card | info card |
| big.pdf | 8.9 MB | 58 ms · 14 MB | 805 ms · 396 MB | 942 ms · 556 MB |
| calendar-large.ics | 712 KB | 38 ms · 9 MB | 218 ms · 234 MB | 347 ms · 502 MB |
| calendar-medium.ics | 18 KB | 36 ms · 8 MB | 188 ms · 222 MB | 201 ms · 535 MB |
| calendar-small.ics | 0 KB | 34 ms · 8 MB | 190 ms · 222 MB | 170 ms · 534 MB |
| config-large.yaml | 2.7 MB | 39 ms · 8 MB | 322 ms · 264 MB | 1.08 s · 736 MB |
| config-medium.yaml | 182 KB | 37 ms · 8 MB | 189 ms · 227 MB | 246 ms · 782 MB |
| config-small.yaml | 1 KB | 55 ms · 8 MB | 190 ms · 225 MB | 206 ms · 712 MB |
| contacts-large.vcf | 681 KB | 52 ms · 10 MB | 228 ms · 240 MB | 314 ms · 689 MB |
| contacts-medium.vcf | 22 KB | 37 ms · 8 MB | 188 ms · 225 MB | 206 ms · 701 MB |
| contacts-small.vcf | 0 KB | 41 ms · 8 MB | 181 ms · 220 MB | 179 ms · 703 MB |
| data-large.json | 8.0 MB | 40 ms · 8 MB | 486 ms · 331 MB | info card |
| data-large.xml | 7.5 MB | 36 ms · 8 MB | 1.16 s · 361 MB | info card |
| data-medium.json | 673 KB | 40 ms · 8 MB | 207 ms · 272 MB | 397 ms · 1.24 GB |
| data-medium.xml | 627 KB | 36 ms · 8 MB | 266 ms · 278 MB | 355 ms · 1.29 GB |
| data-small.json | 1 KB | 36 ms · 7 MB | 181 ms · 273 MB | 225 ms · 1.23 GB |
| data-small.xml | 1 KB | 53 ms · 8 MB | 172 ms · 271 MB | 210 ms · 1.28 GB |
| deck-medium.ppt | 2.3 MB | 36 ms · 8 MB | 528 ms · 337 MB | 297 ms · 1.12 GB |
| deck-medium.pptx | 2.1 MB | 33 ms · 8 MB | 502 ms · 338 MB | 251 ms · 1.12 GB |
| deck-small.ppt | 476 KB | 33 ms · 8 MB | 518 ms · 326 MB | 293 ms · 1.12 GB |
| deck-small.pptx | 243 KB | 41 ms · 8 MB | 435 ms · 325 MB | 228 ms · 1.12 GB |
| deck.ppt | 453 KB | 38 ms · 8 MB | 469 ms · 335 MB | 231 ms · 1.27 GB |
| dl-1.webp | 30 KB | error | 190 ms · 312 MB | 88 ms · 1.12 GB |
| dl-2.webp | 59 KB | error | 184 ms · 320 MB | 92 ms · 1.13 GB |
| dl-3.webp | 198 KB | error | 213 ms · 338 MB | 122 ms · 1.13 GB |
| dl-3B_HEIC_SDR.heic | 4.3 MB | 715 ms · 2.20 GB | 2.77 s · 1.30 GB | 785 ms · 3.35 GB |
| dl-4.webp | 173 KB | error | 189 ms · 353 MB | 109 ms · 1.21 GB |
| dl-5.webp | 81 KB | error | 186 ms · 354 MB | 92 ms · 1.10 GB |
| dl-alterman_security.ppt | 814 KB | 48 ms · 8 MB | 515 ms · 363 MB | 228 ms · 1.10 GB |
| dl-alterman_security.pptx | 933 KB | 75 ms · 9 MB | 461 ms · 352 MB | 230 ms · 1.10 GB |
| dl-aptia.pptx | 389 KB | 88 ms · 15 MB | 477 ms · 351 MB | 228 ms · 1.11 GB |
| dl-attachment_msg_pdf.msg | 70 KB | 59 ms · 11 MB | 772 ms · 489 MB | info card |
| dl-Basic_Expense_Template_2011.xls | 2.5 MB | 56 ms · 12 MB | 698 ms · 393 MB | 464 ms · 1.17 GB |
| dl-bricks.heif | 660 KB | info card | blank | info card |
| dl-ConditionalFormattingSamples.xls | 1.3 MB | 51 ms · 10 MB | 685 ms · 360 MB | 470 ms · 1.11 GB |
| dl-ConditionalFormattingSamples.xlsx | 639 KB | 58 ms · 10 MB | 596 ms · 360 MB | 374 ms · 1.11 GB |
| dl-deep-data.xlsx | 942 KB | error | error | info card |
| dl-drawing.docx | 93 KB | 59 ms · 10 MB | 625 ms · 332 MB | 607 ms · 1.12 GB |
| dl-example_received_unicode.msg | 56 KB | 54 ms · 11 MB | 736 ms · 496 MB | info card |
| dl-GaiaTest.doc | 132 KB | 55 ms · 11 MB | 271 ms · 330 MB | 447 ms · 1.10 GB |
| dl-gallery3-1_webp_a.webp | 18 KB | error | 171 ms · 319 MB | 91 ms · 1.10 GB |
| dl-gallery3-1_webp_ll.webp | 80 KB | error | 162 ms · 321 MB | 75 ms · 1.10 GB |
| dl-iisd_report.ppt | 2.1 MB | 42 ms · 11 MB | 498 ms · 345 MB | 225 ms · 1.11 GB |
| dl-KEY02.pptx | 2.2 MB | 76 ms · 12 MB | 871 ms · 365 MB | 651 ms · 1.13 GB |
| dl-lots-of-recipients.msg | 2.0 MB | 132 ms · 13 MB | 2.16 s · 495 MB | info card |
| dl-o_kurs.doc | 198 KB | 47 ms · 10 MB | 390 ms · 333 MB | 406 ms · 1.11 GB |
| dl-picture.doc | 1.4 MB | 82 ms · 11 MB | 287 ms · 331 MB | 433 ms · 1.11 GB |
| dl-picture.xlsx | 419 KB | 50 ms · 11 MB | 505 ms · 345 MB | 241 ms · 1.12 GB |
| dl-saut_page.docx | 2.8 MB | not timed¹ · 11 MB | 319 ms · 338 MB | 183 ms · 1.11 GB |
| dl-VariousPictures.docx | 101 KB | 62 ms · 11 MB | 325 ms · 344 MB | 460 ms · 1.11 GB |
| doc.docx | 1 KB | 35 ms · 10 MB | 380 ms · 336 MB | 462 ms · 1.11 GB |
| IMG_renamed.jpg | 57 KB | 180 ms · 369 MB | 296 ms · 1.26 GB | 147 ms · 1.45 GB |
| inline.eml | 78 KB | 179 ms · 368 MB | photo missing | source text |
| lib-large.rs | 3.9 MB | 41 ms · 10 MB | 352 ms · 373 MB | 1.03 s · 1.61 GB |
| lib-medium.rs | 267 KB | 41 ms · 10 MB | 202 ms · 341 MB | 311 ms · 1.54 GB |
| lib-small.rs | 2 KB | 45 ms · 10 MB | 183 ms · 339 MB | 214 ms · 1.49 GB |
| mail-large.eml | 1.5 MB | 45 ms · 11 MB | 775 ms · 539 MB | source text |
| mail-medium.eml | 138 KB | 40 ms · 10 MB | 754 ms · 533 MB | source text |
| mail-small.eml | 1 KB | 43 ms · 10 MB | 694 ms · 507 MB | source text |
| mail.eml | 3 KB | 37 ms · 10 MB | 667 ms · 509 MB | source text |
| notes-large.txt | 30.0 MB | 50 ms · 10 MB | 629 ms · 353 MB | info card |
| notes-medium.txt | 1.0 MB | 36 ms · 10 MB | 226 ms · 319 MB | 2.06 s · 1.28 GB |
| notes-small.txt | 4 KB | 38 ms · 10 MB | 192 ms · 316 MB | 1.70 s · 1.28 GB |
| orders-large.csv | 100.0 MB | 39 ms · 10 MB | 824 ms · 342 MB | info card |
| orders-large.tsv | 100.0 MB | 40 ms · 10 MB | 727 ms · 336 MB | info card |
| orders-medium.csv | 5.0 MB | 42 ms · 10 MB | 629 ms · 339 MB | 1.99 s · 1.42 GB |
| orders-medium.tsv | 5.0 MB | 42 ms · 10 MB | 568 ms · 339 MB | 1.91 s · 1.13 GB |
| orders-small.csv | 20 KB | 43 ms · 10 MB | 610 ms · 332 MB | 206 ms · 1.02 GB |
| orders-small.tsv | 20 KB | 44 ms · 10 MB | 544 ms · 332 MB | 200 ms · 1.02 GB |
| page-large.html | 2.3 MB | source text | 1.08 s · 1.05 GB | 749 ms · 1.45 GB |
| page-medium.html | 187 KB | source text | 764 ms · 530 MB | 180 ms · 971 MB |
| page-small.html | 2 KB | source text | 774 ms · 486 MB | 101 ms · 942 MB |
| pdf.pdf | 1.4 MB | 51 ms · 16 MB | 379 ms · 362 MB | 881 ms · 1.02 GB |
| photo-large.bmp | 183.1 MB | 113 ms · 9 MB | 474 ms · 1.06 GB | 306 ms · 2.45 GB |
| photo-large.gif | 21.2 MB | 231 ms · 9 MB | 656 ms · 768 MB | 453 ms · 3.08 GB |
| photo-large.jpg | 1.7 MB | 72 ms · 9 MB | 434 ms · 928 MB | 142 ms · 2.34 GB |
| photo-large.png | 3.8 MB | 120 ms · 9 MB | 559 ms · 1.08 GB | 162 ms · 2.36 GB |
| photo-medium.bmp | 22.9 MB | 63 ms · 9 MB | 231 ms · 472 MB | 127 ms · 2.50 GB |
| photo-medium.gif | 2.7 MB | 60 ms · 9 MB | 275 ms · 396 MB | 147 ms · 2.65 GB |
| photo-medium.jpg | 408 KB | 48 ms · 9 MB | 223 ms · 470 MB | 111 ms · 2.67 GB |
| photo-medium.png | 1.1 MB | 65 ms · 9 MB | 262 ms · 476 MB | 147 ms · 1.70 GB |
| photo-small.bmp | 1.8 MB | 41 ms · 7 MB | 209 ms · 346 MB | 123 ms · 1.72 GB |
| photo-small.gif | 234 KB | 40 ms · 7 MB | 204 ms · 341 MB | 85 ms · 1.73 GB |
| photo-small.jpg | 78 KB | 37 ms · 7 MB | 199 ms · 345 MB | 96 ms · 1.73 GB |
| photo-small.png | 244 KB | 38 ms · 7 MB | 196 ms · 349 MB | 94 ms · 1.74 GB |
| photo.heic | 57 KB | 210 ms · 369 MB | 424 ms · 553 MB | 178 ms · 1.40 GB |
| photo.jpg | 233 KB | 50 ms · 14 MB | 271 ms · 641 MB | 100 ms · 1.16 GB |
| photo.png | 75 KB | 60 ms · 14 MB | 274 ms · 538 MB | 121 ms · 1.23 GB |
| readme-large.md | 661 KB | source text | 967 ms · 847 MB | 390 ms · 1.38 GB |
| readme-medium.md | 53 KB | 39 ms · 6 MB | 813 ms · 573 MB | 107 ms · 1.32 GB |
| readme-small.md | 2 KB | 39 ms · 6 MB | 787 ms · 562 MB | 100 ms · 1.32 GB |
| report-medium.doc | 1.0 MB | 52 ms · 6 MB | 886 ms · 366 MB | 572 ms · 1.21 GB |
| report-medium.docx | 998 KB | 42 ms · 7 MB | 948 ms · 355 MB | 894 ms · 1.19 GB |
| report-medium.odt | 990 KB | 53 ms · 8 MB | 817 ms · 353 MB | 952 ms · 1.20 GB |
| report-medium.pdf | 283 KB | 39 ms · 10 MB | 237 ms · 361 MB | 830 ms · 1.29 GB |
| report-medium.rtf | 10.5 MB | 65 ms · 8 MB | 885 ms · 402 MB | 616 ms · 1.33 GB |
| report-small.doc | 32 KB | 37 ms · 7 MB | 314 ms · 333 MB | 169 ms · 1.29 GB |
| report-small.docx | 14 KB | 39 ms · 7 MB | 334 ms · 338 MB | 193 ms · 1.29 GB |
| report-small.odt | 7 KB | 39 ms · 7 MB | 333 ms · 352 MB | 453 ms · 1.26 GB |
| report-small.pdf | 35 KB | 41 ms · 10 MB | 209 ms · 357 MB | 801 ms · 1.23 GB |
| report-small.rtf | 58 KB | 41 ms · 8 MB | 218 ms · 335 MB | 481 ms · 1.23 GB |
| report.doc | 16 KB | 36 ms · 6 MB | 331 ms · 346 MB | 218 ms · 1.32 GB |
| report.rtf | 11 KB | 37 ms · 6 MB | 203 ms · 345 MB | 463 ms · 1.32 GB |
| rtf-body.msg | 32 KB | 36 ms · 8 MB | info card | info card |
| sales-medium.ods | 446 KB | 86 ms · 16 MB | 687 ms · 378 MB | 367 ms · 1.23 GB |
| sales-medium.xls | 1000 KB | 75 ms · 15 MB | 596 ms · 377 MB | 256 ms · 1.23 GB |
| sales-medium.xlsb | 295 KB | 40 ms · 12 MB | 532 ms · 358 MB | 248 ms · 1.21 GB |
| sales-medium.xlsx | 412 KB | 66 ms · 13 MB | 565 ms · 363 MB | 294 ms · 1.22 GB |
| sales-small.ods | 8 KB | 37 ms · 9 MB | 578 ms · 374 MB | 280 ms · 1.22 GB |
| sales-small.xls | 37 KB | 39 ms · 9 MB | 526 ms · 376 MB | 235 ms · 1.22 GB |
| sales-small.xlsb | 13 KB | 36 ms · 10 MB | 542 ms · 380 MB | 229 ms · 1.21 GB |
| sales-small.xlsx | 14 KB | 36 ms · 8 MB | 555 ms · 377 MB | 224 ms · 1.22 GB |
| scan-large.tif | 219.6 MB | 130 ms · 13 MB | 372 ms · 429 MB | 271 ms · 3.15 GB |
| scan-medium.tif | 43.8 MB | 124 ms · 13 MB | 377 ms · 430 MB | 169 ms · 2.21 GB |
| scan-small.tif | 3.7 MB | 99 ms · 11 MB | 348 ms · 424 MB | 131 ms · 1.98 GB |
| script-large.py | 3.0 MB | 35 ms · 8 MB | 349 ms · 390 MB | 1.23 s · 2.24 GB |
| script-medium.py | 205 KB | 37 ms · 8 MB | 228 ms · 366 MB | 292 ms · 2.18 GB |
| script-small.py | 1 KB | 36 ms · 8 MB | 203 ms · 366 MB | 230 ms · 2.18 GB |
| server-large.log | 300.0 MB | 39 ms · 8 MB | 535 ms · 400 MB | info card |
| server-medium.log | 20.0 MB | 50 ms · 8 MB | 734 ms · 426 MB | info card |
| server-small.log | 64 KB | 35 ms · 8 MB | 221 ms · 368 MB | 233 ms · 2.12 GB |
| settings-large.ini | 187 KB | 35 ms · 8 MB | 227 ms · 368 MB | 263 ms · 2.18 GB |
| settings-medium.ini | 12 KB | 37 ms · 8 MB | 223 ms · 367 MB | 217 ms · 2.18 GB |
| settings-small.ini | 0 KB | 53 ms · 8 MB | 201 ms · 363 MB | 383 ms · 2.20 GB |
| SOURCES.txt | 4 KB | 37 ms · 8 MB | 204 ms · 368 MB | 1.52 s · 2.09 GB |

### Where qlite is weaker

**HEIC memory.** qlite decodes HEIC in a short-lived helper process using Windows' HEVC decoder. Photos from phones, which are stored as tiles, take about 60 MB; single-image HEICs take far more: 369 MB for the 12-megapixel `photo.heic` (also inside `IMG_renamed.jpg` and `inline.eml`) and 2.2 GB for the 45-megapixel `dl-3B_HEIC_SDR.heic`, more than QuickLook's 1.3 GB. The memory is freed as soon as the decode ends. Since 0.1.4 single-image HEICs are decoded with two threads instead of one per processor, and the decoder process is capped at 1.5 GB (a photo that would need more shows its embedded thumbnail). In a separate test, decoding to a 1920×1080 window, that brought the 45-megapixel sample from 2.2 to 1.4 GB committed and the 12-megapixel photo from 359 to 252 MB, at about the same speed. This 127-file run has not been repeated with 0.1.4.

**WebP in this build.** All seven WebP samples showed "Cannot read this image: The component initialization has failed", although they opened in the 2026-12-01 run: Windows' WebP Image Extension failed to start. Since 0.1.4 qlite decodes WebP itself and no longer needs that extension. `dl-bricks.heif` is VVC-coded, which Windows has no decoder for.

**Source instead of a rendered page.** HTML files and large Markdown files (`readme-large.md`, 661 KB) are shown as text.

**Office fidelity.** qlite draws Office files itself, so some things are missing that QuickLook and Peek (which use Office's preview handlers) show: slide graphics in `.ppt`, some pictures in Word and Excel. The [earlier run](#where-qlite-is-weaker-2) lists them file by file.

**What the others did not preview:** QuickLook showed file-info cards for the two `.msg` files with RTF bodies, a blank window for the `.heif`, an error for the damaged `dl-deep-data.xlsx` (qlite also errors on it) and a broken picture inside `inline.eml`. Peek showed file-info cards for all five `.msg` files, the `.heif`, the damaged xlsx, and seven large text, JSON, XML, CSV and log files (it has size limits), and showed every `.eml` as message source.

### Files

- [`bench/2026-12-06/runs.csv`](bench/2026-12-06/runs.csv): every measured preview.
- [`bench/2026-12-06/summary.csv`](bench/2026-12-06/summary.csv) and [`summary.md`](bench/2026-12-06/summary.md): the medians per file.
- [`bench/2026-12-06/idle.csv`](bench/2026-12-06/idle.csv): resident memory.
- [`bench/2026-12-06/review.txt`](bench/2026-12-06/review.txt): the screenshot review.
- [`bench/2026-12-06/shots/`](bench/2026-12-06/shots/): a Word, an Excel, a PowerPoint and a mail file in each app.

**Run it yourself**

```powershell
# 1. make a folder of test files (Office files need Word, Excel and PowerPoint installed)
powershell -ExecutionPolicy Bypass -File .\dist\make-bench-test.ps1 -Out "D:\Bench Test"
# 2. compare (presses keys in an Explorer window for about 45 minutes; leave the mouse and keyboard alone)
powershell -ExecutionPolicy Bypass -File .\dist\compare-quicklook.ps1 -Folder "D:\Bench Test" -Runs 3 -StableMs 1000 -PauseMs 150 -Plugins AsInstalled -Peek -Out "D:\Bench Results"
```

It stops qlite and QuickLook while it runs and starts them again at the end; PowerToys is left running. Leave out `-Peek` if PowerToys isn't installed, or add `-OnePerType` for a quick run on one file per type. Check `shots\report.html`: a window that shows an error or a file-info card still counts as a window.

**Caveats.** One PC. Times come from screen captures, so they are good to a few milliseconds. Generated files are synthetic; real documents vary more.

---

## Earlier run (2026-12-01): qlite vs QuickLook, 127 files

Measured on one Windows 11 PC on 2026-12-01 over 127 files of 37 types (generated small, medium and large files plus public real-world samples). Every preview was checked by screenshot; error cards, file-info cards and blank windows are listed as **no preview** and are not counted.

| | qlite | QuickLook 4.5 |
|---|---:|---:|
| Faster on | **122 of 122** files | 0 of 122 |
| Median time to a finished preview | **88 ms** | 328 ms |
| Median CPU per preview | **78 ms** | 625 ms |
| Median peak RAM while previewing (private) | **5 MB** | 392 MB |
| Resident when idle (private) | **2.1 MB** (Helper) | 84 MB after start, 314 MB after the run |

Where qlite is weaker is listed in [its own section](#where-qlite-is-weaker-2): HEIC memory, and missing graphics in some Office files.

This run asked each app for a preview directly (`-Invoke Pipe`: a fresh qlite Viewer per file, and QuickLook's own named pipe) instead of pressing Space in Explorer, so there is no Explorer lookup and no reuse of a hidden qlite Viewer in it. Its times are not comparable with the run above.

### What is measured

[`dist/compare-quicklook.ps1`](dist/compare-quicklook.ps1) asks each app for a preview the way Explorer's Space key does (qlite: a fresh Viewer process per preview, as its Helper starts one; QuickLook: the `Invoke` message on its own named pipe, so the resident QuickLook.exe does the work) and measures, per file:

- **Time**: from the request until the preview window stops changing on screen. The window is captured about every 30 ms (so times are good to about ±30 ms); *settled* means 1.5 s with no visible change, and the time reported is the last change. A window that is one flat colour is never accepted as a preview, so a blank or still-loading window does not count as finished.
- **CPU**: user + kernel time of the app's processes from the request until settled (plus the 1.5 s quiet period), summed over all cores. Windows counts CPU in 15.6 ms ticks.
- **RAM**: the highest total private bytes of the app's processes while the preview was open. That covers the app's own process tree, processes it starts for the preview (their own peak counters, so short spikes are caught), and helpers it reaches through Windows: `prevhost.exe`, `dllhost.exe`, WebView2, and the hidden Word, Excel and PowerPoint that serve Office preview handlers (already-running ones count with their growth during the preview). Office processes with a visible document window are never counted. For qlite the idle Helper (2.1 MB) is added to each preview.

Each file was previewed once to warm up (so both apps read it from the OS cache) and then 3 times per app, alternating which app went first; medians are reported. QuickLook stayed running between previews, as it does in normal use.

### System

| | |
|---|---|
| Windows | Windows 11 Home 24H2, build 26100.9711 |
| CPU | Intel Core i7-12700 (12 cores, 20 threads) |
| RAM | 64 GB |
| Disk holding the files | 1 TB SATA HDD (7200 rpm) |
| qlite | Viewer built 2026-11-30 (exe sha256 080579136D22…) |
| QuickLook | 4.5.0, no user plugins (a separate run with two plugins is below) |
| Microsoft Office | Microsoft 365, version 16.0.20625 (QuickLook's Office previews use it) |

### Results by file type

Medians over the files of each type where both apps showed a real preview. *Added* is QuickLook's peak minus what it held just before the preview (its resident process grows during a session, from 84 MB to 314 MB here).

| Type | Files | qlite time | QuickLook time | qlite faster by | qlite CPU | QuickLook CPU | qlite RAM | QuickLook RAM | QuickLook added |
|---|---:|---:|---:|---:|---:|---:|---:|---:|---:|
| bmp | 3 | 99 ms | 234 ms | 2.4× | 78 ms | 234 ms | 8 MB | 412 MB | 57 MB |
| csv | 3 | 84 ms | 548 ms | 6.5× | 78 ms | 531 ms | 4 MB | 289 MB | 21 MB |
| doc | 6 | 85 ms | 283 ms | 3.3× | 62 ms | 1.08 s | 5 MB | 391 MB | 210 MB |
| docx | 6 | 88 ms | 305 ms | 3.5× | 78 ms | 1.08 s | 5 MB | 406 MB | 213 MB |
| eml | 5 | 87 ms | 641 ms | 7.4× | 62 ms | 2.30 s | 5 MB | 535 MB | 354 MB |
| gif | 3 | 123 ms | 266 ms | 2.2× | 109 ms | 219 ms | 8 MB | 359 MB | 29 MB |
| heic | 2 | 258 ms | 341 ms | 1.3× | 281 ms | 359 ms | 445 MB | 369 MB | 167 MB |
| html | 3 | 86 ms | 630 ms | 7.3× | 62 ms | 1.58 s | 4 MB | 452 MB | 197 MB |
| ics | 3 | 84 ms | 186 ms | 2.2× | 78 ms | 141 ms | 5 MB | 166 MB | 8 MB |
| ini | 3 | 88 ms | 182 ms | 2.1× | 62 ms | 156 ms | 4 MB | 306 MB | 6 MB |
| jpg | 5 | 111 ms | 214 ms | 1.9× | 94 ms | 250 ms | 8 MB | 551 MB | 149 MB |
| json | 3 | 88 ms | 174 ms | 2.0× | 62 ms | 203 ms | 5 MB | 210 MB | 6 MB |
| log | 3 | 87 ms | 487 ms | 5.6× | 78 ms | 453 ms | 5 MB | 347 MB | 48 MB |
| md | 3 | 85 ms | 671 ms | 7.9× | 62 ms | 1.73 s | 5 MB | 513 MB | 220 MB |
| msg | 3 | 101 ms | 707 ms | 7.0× | 94 ms | 1.70 s | 7 MB | 425 MB | 249 MB |
| ods | 2 | 90 ms | 1.26 s | 14.1× | 78 ms | 3.31 s | 5 MB | 616 MB | 424 MB |
| odt | 2 | 86 ms | 296 ms | 3.5× | 62 ms | 1.14 s | 5 MB | 435 MB | 207 MB |
| pdf | 4 | 91 ms | 201 ms | 2.2× | 62 ms | 969 ms | 11 MB | 425 MB | 201 MB |
| png | 4 | 109 ms | 214 ms | 2.0× | 78 ms | 234 ms | 8 MB | 432 MB | 76 MB |
| ppt | 5 | 85 ms | 1.24 s | 14.7× | 62 ms | 2.41 s | 4 MB | 441 MB | 287 MB |
| pptx | 5 | 86 ms | 1.19 s | 13.8× | 62 ms | 2.23 s | 5 MB | 466 MB | 310 MB |
| py | 3 | 84 ms | 183 ms | 2.2× | 78 ms | 172 ms | 4 MB | 309 MB | 10 MB |
| rs | 3 | 83 ms | 177 ms | 2.1× | 62 ms | 156 ms | 4 MB | 257 MB | 7 MB |
| rtf | 3 | 91 ms | 180 ms | 2.0× | 78 ms | 906 ms | 5 MB | 424 MB | 198 MB |
| tif | 3 | 184 ms | 307 ms | 1.7× | 156 ms | 328 ms | 10 MB | 374 MB | 36 MB |
| tsv | 3 | 85 ms | 471 ms | 5.6× | 78 ms | 453 ms | 5 MB | 285 MB | 18 MB |
| txt | 3 | 84 ms | 626 ms | 7.5× | 78 ms | 203 ms | 4 MB | 259 MB | 7 MB |
| vcf | 3 | 86 ms | 172 ms | 2.0× | 78 ms | 172 ms | 5 MB | 174 MB | 6 MB |
| webp | 7 | 146 ms | 160 ms | 1.1× | 109 ms | 172 ms | 7 MB | 211 MB | 7 MB |
| xls | 4 | 85 ms | 1.21 s | 14.2× | 62 ms | 2.77 s | 5 MB | 429 MB | 268 MB |
| xlsb | 2 | 84 ms | 1.14 s | 13.5× | 78 ms | 3.17 s | 5 MB | 624 MB | 431 MB |
| xlsx | 4 | 86 ms | 1.18 s | 13.8× | 78 ms | 3.20 s | 5 MB | 608 MB | 430 MB |
| xml | 3 | 84 ms | 248 ms | 3.0× | 78 ms | 250 ms | 4 MB | 215 MB | 8 MB |
| yaml | 3 | 85 ms | 169 ms | 2.0× | 62 ms | 188 ms | 4 MB | 168 MB | 7 MB |
| zip | 2 | 82 ms | 150 ms | 1.8× | 62 ms | 141 ms | 4 MB | 128 MB | 7 MB |

### QuickLook with plugins

QuickLook's two "native" plugins were installed for one run over the Office, PDF and mail files: [OfficeViewer-Native](https://github.com/QL-Win/QuickLook.Plugin.OfficeViewer-Native) v2 (replaces the built-in Office viewer, uses the installed Office) and [PdfViewer-Native](https://github.com/QL-Win/QuickLook.Plugin.PdfViewer-Native) v2 (shows PDFs in WebView2/Edge). They were removed again afterwards.

| Type | Files | qlite time | QuickLook time | QuickLook + plugins time | qlite RAM | QuickLook RAM | QuickLook + plugins RAM |
|---|---:|---:|---:|---:|---:|---:|---:|
| doc | 6 | 85 ms | 283 ms | 292 ms | 5 MB | 391 MB | 375 MB |
| docx | 6 | 88 ms | 305 ms | 313 ms | 5 MB | 406 MB | 375 MB |
| eml | 5 | 87 ms | 641 ms | 643 ms | 5 MB | 535 MB | 516 MB |
| msg | 3 | 101 ms | 707 ms | 737 ms | 7 MB | 425 MB | 399 MB |
| ods | 2 | 90 ms | 1.26 s | 1.07 s | 5 MB | 616 MB | 639 MB |
| odt | 2 | 86 ms | 296 ms | 272 ms | 5 MB | 435 MB | 392 MB |
| pdf | 4 | 91 ms | 201 ms | 1.19 s | 11 MB | 425 MB | 689 MB |
| ppt | 5 | 85 ms | 1.24 s | 1.26 s | 4 MB | 441 MB | 421 MB |
| pptx | 5 | 86 ms | 1.19 s | 1.22 s | 5 MB | 466 MB | 443 MB |
| rtf | 3 | 91 ms | 180 ms | 763 ms | 5 MB | 424 MB | 408 MB |
| xls | 4 | 85 ms | 1.21 s | 1.09 s | 5 MB | 429 MB | 405 MB |
| xlsb | 2 | 84 ms | 1.14 s | 1.03 s | 5 MB | 624 MB | 628 MB |
| xlsx | 4 | 86 ms | 1.18 s | 1.11 s | 5 MB | 608 MB | 602 MB |

The plugins do not make QuickLook faster. Office files come out about the same (QuickLook's built-in Office viewer already uses Office's own preview handlers; spreadsheets were about 10% quicker, RTF 4× slower because it now goes through Word), and PDFs became about 6× slower and 60% heavier in WebView2. The rendering is Office's and Edge's own, so fidelity is what Office and Edge show. In every row qlite stays 3–14× faster and uses a hundredth of the memory.

### Idle memory

| | Private | Working set |
|---|---:|---:|
| qlite Helper (resident, waits for Space) | 2.1 MB | 12.7 MB |
| QuickLook.exe just after start | 84.1 MB | 110.5 MB |
| QuickLook.exe after the 127-file run | 313.8 MB | 380.6 MB |

A qlite Viewer process exists only while a preview is open (in this 2026-12-01 build it exited when the preview closed; since 0.1.4 it waits hidden for 5 s first), so after a preview qlite is back to the Helper alone.

### Office previews in QuickLook run inside Word, Excel and PowerPoint

QuickLook's Office viewer (built-in and the native plugin alike) hosts Microsoft Office's own preview handlers, which Windows runs inside hidden `WINWORD.EXE`, `EXCEL.EXE` and `POWERPNT.EXE` processes started through COM, outside QuickLook's process tree. Reproduced on this PC with one file of each kind:

- Word starts on the first doc/docx/rtf preview and **stays running afterwards** (about 160 MB), reused by later previews.
- Excel and PowerPoint start for each preview (150–190 MB) and exit when the preview closes.
- Two of the sample documents are in Russian. For those, the Word behind the preview showed a "Cannot find the proofing tools for Russian" dialog and stayed stuck on it, so the next preview started another Word. Over this session 13 hidden Word processes piled up that way (about 1.3 GB in total); they were closed by hand.

All QuickLook Office numbers on this page include those processes. Without them QuickLook's Office previews looked like about 150 MB; with them it is 400–620 MB.

### No preview

| File | qlite | QuickLook |
|---|---|---|
| big-rtf-body.msg | preview | file-info card (MailViewer crash) |
| dl-bricks.heif | info card (HEVC extension needed) | error (compression not supported) |
| dl-deep-data.xlsx | error card (invalid zip) | COM error from the Excel preview handler |
| rtf-body.msg | preview | file-info card |

### Where qlite is weaker

**HEIC memory.** qlite decodes HEIC in a short-lived helper process. It is fast (the 4.3 MB HDR sample in 0.89 s against QuickLook's 2.7 s), but that helper peaks at **2.37 GB** committed (645 MB working set) on the 4.3 MB HDR sample and about 440 MB on a 12-megapixel photo, against QuickLook's 1.05 GB and 370 MB. The Viewer itself stays near 5 MB.

**What the screenshots show qlite leaving out** (QuickLook shows these):

- PowerPoint `.ppt` (binary): a text outline of the slides, not the slides.
- PowerPoint `.pptx`: slide backgrounds and picture fills, theme artwork, and embedded objects (shown as "Embedded object" placeholders). `dl-aptia.pptx` is a white slide with one line of text where QuickLook shows the full designed slide.
- Word: WMF/EMF/PICT pictures appear as "Picture" placeholders (`dl-picture.doc`, `dl-VariousPictures.docx`); a logo is missing in `dl-GaiaTest.doc`.
- Excel: a picture placed on the sheet is not drawn (`dl-picture.xlsx`).
- HTML is shown as source, not rendered.
- Markdown is shown as plain text when the file is large (`readme-large.md`, 661 KB); small and medium files render.

**What QuickLook does that qlite does not** (no qlite viewer at all): video and audio, fonts, 3D models, archives other than zip, executables and certificates (QuickLook's AppViewer, PEViewer, CertViewer, FontViewer, HelixViewer, VideoViewer and others). These types were not in this benchmark.

**What qlite does that QuickLook did not:** `.msg` with an RTF body, `.heic` inside an email, and the whole of large text and log files (QuickLook loads the first 5 MB).

### Every file

Time · CPU · peak private RAM, medians of 3 runs.

| File | Size | qlite | QuickLook |
|---|---:|---|---|
| archive-medium.zip | 5.0 MB | 82 ms · 62 ms · 4 MB | 224 ms · 203 ms · 128 MB |
| archive-small.zip | 242 KB | 84 ms · 78 ms · 4 MB | 150 ms · 141 ms · 129 MB |
| big-rtf-body.msg | 1.3 MB | 86 ms · 234 ms · 11 MB | no preview |
| big.pdf | 8.9 MB | 106 ms · 78 ms · 14 MB | 842 ms · 1.00 s · 350 MB |
| calendar-large.ics | 712 KB | 84 ms · 78 ms · 6 MB | 200 ms · 203 ms · 178 MB |
| calendar-medium.ics | 18 KB | 83 ms · 109 ms · 5 MB | 186 ms · 141 ms · 165 MB |
| calendar-small.ics | 0 KB | 88 ms · 62 ms · 4 MB | 171 ms · 141 ms · 166 MB |
| config-large.yaml | 2.7 MB | 85 ms · 78 ms · 4 MB | 319 ms · 359 ms · 202 MB |
| config-medium.yaml | 182 KB | 86 ms · 62 ms · 4 MB | 168 ms · 188 ms · 168 MB |
| config-small.yaml | 1 KB | 84 ms · 62 ms · 5 MB | 169 ms · 188 ms · 168 MB |
| contacts-large.vcf | 681 KB | 87 ms · 78 ms · 7 MB | 201 ms · 219 ms · 182 MB |
| contacts-medium.vcf | 22 KB | 86 ms · 78 ms · 5 MB | 172 ms · 172 ms · 174 MB |
| contacts-small.vcf | 0 KB | 82 ms · 78 ms · 4 MB | 156 ms · 172 ms · 169 MB |
| data-large.json | 8.0 MB | 88 ms · 62 ms · 5 MB | 461 ms · 484 ms · 263 MB |
| data-large.xml | 7.5 MB | 84 ms · 78 ms · 4 MB | 1.12 s · 1.08 s · 303 MB |
| data-medium.json | 673 KB | 91 ms · 62 ms · 5 MB | 174 ms · 203 ms · 210 MB |
| data-medium.xml | 627 KB | 83 ms · 78 ms · 4 MB | 248 ms · 250 ms · 215 MB |
| data-small.json | 1 KB | 86 ms · 62 ms · 4 MB | 152 ms · 156 ms · 205 MB |
| data-small.xml | 1 KB | 86 ms · 47 ms · 4 MB | 167 ms · 172 ms · 206 MB |
| deck-medium.ppt | 2.3 MB | 93 ms · 78 ms · 5 MB | 1.25 s · 2.36 s · 441 MB |
| deck-medium.pptx | 2.1 MB | 83 ms · 62 ms · 5 MB | 1.19 s · 2.23 s · 438 MB |
| deck-small.ppt | 476 KB | 87 ms · 62 ms · 4 MB | 1.24 s · 2.41 s · 441 MB |
| deck-small.pptx | 243 KB | 85 ms · 94 ms · 5 MB | 1.20 s · 2.16 s · 439 MB |
| deck.ppt | 453 KB | 83 ms · 62 ms · 4 MB | 1.93 s · 2.17 s · 440 MB |
| dl-1.webp | 30 KB | 138 ms · 109 ms · 7 MB | 153 ms · 172 ms · 209 MB |
| dl-2.webp | 59 KB | 146 ms · 94 ms · 7 MB | 159 ms · 156 ms · 211 MB |
| dl-3.webp | 198 KB | 161 ms · 125 ms · 11 MB | 185 ms · 188 ms · 231 MB |
| dl-3B_HEIC_SDR.heic | 4.3 MB | 903 ms · 3.14 s · 2.32 GB | 2.73 s · 2.83 s · 1.03 GB |
| dl-4.webp | 173 KB | 153 ms · 78 ms · 11 MB | 187 ms · 188 ms · 227 MB |
| dl-5.webp | 81 KB | 152 ms · 125 ms · 11 MB | 182 ms · 188 ms · 221 MB |
| dl-alterman_security.ppt | 814 KB | 85 ms · 78 ms · 5 MB | 1.20 s · 2.45 s · 470 MB |
| dl-alterman_security.pptx | 933 KB | 86 ms · 62 ms · 5 MB | 1.19 s · 2.50 s · 466 MB |
| dl-aptia.pptx | 389 KB | 92 ms · 62 ms · 5 MB | 1.17 s · 2.22 s · 469 MB |
| dl-attachment_msg_pdf.msg | 70 KB | 101 ms · 94 ms · 11 MB | 707 ms · 1.56 s · 331 MB |
| dl-Basic_Expense_Template_2011.xls | 2.5 MB | 79 ms · 62 ms · 5 MB | 1.38 s · 2.62 s · 429 MB |
| dl-bricks.heif | 660 KB | no preview | no preview |
| dl-ConditionalFormattingSamples.xls | 1.3 MB | 86 ms · 62 ms · 5 MB | 1.38 s · 2.77 s · 392 MB |
| dl-ConditionalFormattingSamples.xlsx | 639 KB | 92 ms · 78 ms · 5 MB | 1.29 s · 2.61 s · 401 MB |
| dl-deep-data.xlsx | 942 KB | no preview | no preview |
| dl-drawing.docx | 93 KB | 88 ms · 125 ms · 6 MB | 168 ms · 438 ms · 251 MB |
| dl-example_received_unicode.msg | 56 KB | 94 ms · 78 ms · 5 MB | 634 ms · 1.70 s · 425 MB |
| dl-GaiaTest.doc | 132 KB | 79 ms · 62 ms · 4 MB | 272 ms · 703 ms · 317 MB |
| dl-gallery3-1_webp_a.webp | 18 KB | 143 ms · 94 ms · 7 MB | 160 ms · 141 ms · 205 MB |
| dl-gallery3-1_webp_ll.webp | 80 KB | 141 ms · 125 ms · 7 MB | 144 ms · 141 ms · 206 MB |
| dl-iisd_report.ppt | 2.1 MB | 84 ms · 62 ms · 4 MB | 1.20 s · 2.69 s · 582 MB |
| dl-KEY02.pptx | 2.2 MB | 89 ms · 78 ms · 5 MB | 1.61 s · 2.91 s · 600 MB |
| dl-lots-of-recipients.msg | 2.0 MB | 101 ms · 141 ms · 7 MB | 2.11 s · 3.36 s · 563 MB |
| dl-o_kurs.doc | 198 KB | 95 ms · 78 ms · 5 MB | 182 ms · 688 ms · 333 MB |
| dl-picture.doc | 1.4 MB | 85 ms · 78 ms · 5 MB | 328 ms · 1.08 s · 391 MB |
| dl-picture.xlsx | 419 KB | 85 ms · 78 ms · 5 MB | 1.32 s · 3.41 s · 608 MB |
| dl-saut_page.docx | 2.8 MB | 89 ms · 78 ms · 5 MB | 321 ms · 1.08 s · 395 MB |
| dl-VariousPictures.docx | 101 KB | 95 ms · 78 ms · 5 MB | 305 ms · 1.03 s · 406 MB |
| doc.docx | 1 KB | 93 ms · 47 ms · 5 MB | 410 ms · 1.19 s · 412 MB |
| IMG_renamed.jpg | 57 KB | 262 ms · 359 ms · 445 MB | 310 ms · 641 ms · 1.15 GB |
| inline.eml | 78 KB | 310 ms · 62 ms · 5 MB | 675 ms · 2.50 s · 531 MB |
| lib-large.rs | 3.9 MB | 82 ms · 78 ms · 4 MB | 326 ms · 344 ms · 287 MB |
| lib-medium.rs | 267 KB | 83 ms · 62 ms · 4 MB | 177 ms · 156 ms · 257 MB |
| lib-small.rs | 2 KB | 83 ms · 62 ms · 4 MB | 167 ms · 141 ms · 249 MB |
| mail-large.eml | 1.5 MB | 90 ms · 78 ms · 5 MB | 701 ms · 2.30 s · 568 MB |
| mail-medium.eml | 138 KB | 85 ms · 78 ms · 5 MB | 641 ms · 2.16 s · 549 MB |
| mail-small.eml | 1 KB | 85 ms · 47 ms · 4 MB | 619 ms · 2.42 s · 533 MB |
| mail.eml | 3 KB | 87 ms · 62 ms · 4 MB | 626 ms · 2.25 s · 535 MB |
| notes-large.txt | 30.0 MB | 85 ms · 78 ms · 5 MB | 626 ms · 578 ms · 299 MB |
| notes-medium.txt | 1.0 MB | 82 ms · 62 ms · 4 MB | 205 ms · 203 ms · 259 MB |
| notes-small.txt | 4 KB | 84 ms · 78 ms · 4 MB | 914 ms · 188 ms · 257 MB |
| orders-large.csv | 100.0 MB | 86 ms · 78 ms · 5 MB | 678 ms · 719 ms · 293 MB |
| orders-large.tsv | 100.0 MB | 82 ms · 78 ms · 5 MB | 615 ms · 609 ms · 287 MB |
| orders-medium.csv | 5.0 MB | 84 ms · 78 ms · 4 MB | 548 ms · 531 ms · 289 MB |
| orders-medium.tsv | 5.0 MB | 87 ms · 78 ms · 4 MB | 471 ms · 453 ms · 285 MB |
| orders-small.csv | 20 KB | 84 ms · 78 ms · 4 MB | 539 ms · 469 ms · 278 MB |
| orders-small.tsv | 20 KB | 85 ms · 62 ms · 5 MB | 464 ms · 422 ms · 279 MB |
| page-large.html | 2.3 MB | 87 ms · 62 ms · 5 MB | 857 ms · 2.52 s · 842 MB |
| page-medium.html | 187 KB | 84 ms · 62 ms · 4 MB | 630 ms · 1.58 s · 452 MB |
| page-small.html | 2 KB | 86 ms · 78 ms · 4 MB | 611 ms · 1.34 s · 422 MB |
| pdf.pdf | 1.4 MB | 105 ms · 78 ms · 12 MB | 339 ms · 1.09 s · 443 MB |
| photo-large.bmp | 183.1 MB | 158 ms · 141 ms · 8 MB | 376 ms · 469 ms · 1.06 GB |
| photo-large.gif | 21.2 MB | 274 ms · 266 ms · 8 MB | 616 ms · 625 ms · 884 MB |
| photo-large.jpg | 1.7 MB | 137 ms · 109 ms · 8 MB | 341 ms · 375 ms · 930 MB |
| photo-large.png | 3.8 MB | 176 ms · 156 ms · 8 MB | 480 ms · 578 ms · 1.24 GB |
| photo-medium.bmp | 22.9 MB | 99 ms · 78 ms · 8 MB | 234 ms · 234 ms · 412 MB |
| photo-medium.gif | 2.7 MB | 123 ms · 109 ms · 8 MB | 266 ms · 219 ms · 359 MB |
| photo-medium.jpg | 408 KB | 111 ms · 94 ms · 8 MB | 211 ms · 219 ms · 410 MB |
| photo-medium.png | 1.1 MB | 109 ms · 78 ms · 8 MB | 253 ms · 234 ms · 432 MB |
| photo-small.bmp | 1.8 MB | 92 ms · 78 ms · 6 MB | 179 ms · 188 ms · 307 MB |
| photo-small.gif | 234 KB | 92 ms · 94 ms · 6 MB | 180 ms · 125 ms · 300 MB |
| photo-small.jpg | 78 KB | 91 ms · 62 ms · 6 MB | 177 ms · 141 ms · 304 MB |
| photo-small.png | 244 KB | 88 ms · 78 ms · 6 MB | 187 ms · 172 ms · 304 MB |
| photo.heic | 57 KB | 258 ms · 281 ms · 445 MB | 341 ms · 359 ms · 369 MB |
| photo.jpg | 233 KB | 104 ms · 78 ms · 8 MB | 214 ms · 250 ms · 551 MB |
| photo.png | 75 KB | 114 ms · 94 ms · 8 MB | 214 ms · 250 ms · 506 MB |
| readme-large.md | 661 KB | 85 ms · 62 ms · 4 MB | 808 ms · 2.31 s · 715 MB |
| readme-medium.md | 53 KB | 88 ms · 78 ms · 5 MB | 648 ms · 1.73 s · 513 MB |
| readme-small.md | 2 KB | 85 ms · 62 ms · 5 MB | 671 ms · 1.64 s · 497 MB |
| report-medium.doc | 1.0 MB | 93 ms · 78 ms · 6 MB | 807 ms · 1.70 s · 454 MB |
| report-medium.docx | 998 KB | 88 ms · 78 ms · 5 MB | 873 ms · 1.62 s · 440 MB |
| report-medium.odt | 990 KB | 96 ms · 78 ms · 5 MB | 878 ms · 1.80 s · 435 MB |
| report-medium.pdf | 283 KB | 91 ms · 62 ms · 9 MB | 201 ms · 969 ms · 427 MB |
| report-medium.rtf | 10.5 MB | 93 ms · 109 ms · 5 MB | 841 ms · 1.64 s · 479 MB |
| report-small.doc | 32 KB | 80 ms · 62 ms · 5 MB | 298 ms · 1.19 s · 455 MB |
| report-small.docx | 14 KB | 86 ms · 62 ms · 5 MB | 294 ms · 1.11 s · 443 MB |
| report-small.odt | 7 KB | 86 ms · 62 ms · 5 MB | 296 ms · 1.14 s · 440 MB |
| report-small.pdf | 35 KB | 88 ms · 62 ms · 11 MB | 178 ms · 906 ms · 425 MB |
| report-small.rtf | 58 KB | 84 ms · 62 ms · 5 MB | 180 ms · 906 ms · 416 MB |
| report.doc | 16 KB | 87 ms · 62 ms · 4 MB | 283 ms · 1.12 s · 438 MB |
| report.rtf | 11 KB | 91 ms · 78 ms · 5 MB | 180 ms · 891 ms · 424 MB |
| rtf-body.msg | 32 KB | 96 ms · 78 ms · 5 MB | no preview |
| sales-medium.ods | 446 KB | 101 ms · 141 ms · 13 MB | 1.81 s · 3.70 s · 616 MB |
| sales-medium.xls | 1,000 KB | 96 ms · 109 ms · 12 MB | 1.21 s · 3.28 s · 618 MB |
| sales-medium.xlsb | 295 KB | 90 ms · 109 ms · 9 MB | 1.17 s · 3.47 s · 624 MB |
| sales-medium.xlsx | 412 KB | 93 ms · 172 ms · 10 MB | 1.18 s · 3.20 s · 625 MB |
| sales-small.ods | 8 KB | 90 ms · 78 ms · 5 MB | 1.26 s · 3.31 s · 616 MB |
| sales-small.xls | 37 KB | 85 ms · 78 ms · 4 MB | 1.17 s · 3.20 s · 629 MB |
| sales-small.xlsb | 13 KB | 84 ms · 78 ms · 5 MB | 1.14 s · 3.17 s · 625 MB |
| sales-small.xlsx | 14 KB | 86 ms · 78 ms · 5 MB | 1.15 s · 3.23 s · 627 MB |
| scan-large.tif | 219.6 MB | 190 ms · 172 ms · 10 MB | 326 ms · 344 ms · 384 MB |
| scan-medium.tif | 43.8 MB | 184 ms · 156 ms · 10 MB | 307 ms · 297 ms · 374 MB |
| scan-small.tif | 3.7 MB | 154 ms · 125 ms · 8 MB | 287 ms · 328 ms · 372 MB |
| script-large.py | 3.0 MB | 84 ms · 62 ms · 4 MB | 293 ms · 297 ms · 329 MB |
| script-medium.py | 205 KB | 83 ms · 78 ms · 4 MB | 183 ms · 172 ms · 309 MB |
| script-small.py | 1 KB | 86 ms · 78 ms · 4 MB | 181 ms · 172 ms · 304 MB |
| server-large.log | 300.0 MB | 88 ms · 62 ms · 5 MB | 487 ms · 453 ms · 347 MB |
| server-medium.log | 20.0 MB | 85 ms · 78 ms · 5 MB | 638 ms · 656 ms · 348 MB |
| server-small.log | 64 KB | 87 ms · 78 ms · 4 MB | 185 ms · 172 ms · 308 MB |
| settings-large.ini | 187 KB | 88 ms · 78 ms · 5 MB | 182 ms · 156 ms · 305 MB |
| settings-medium.ini | 12 KB | 88 ms · 62 ms · 4 MB | 185 ms · 188 ms · 306 MB |
| settings-small.ini | 0 KB | 87 ms · 62 ms · 4 MB | 165 ms · 156 ms · 306 MB |

### Screenshots

**report-medium.docx**

![report-medium.docx](bench/shots/report-medium.docx.png)

**dl-aptia.pptx**

![dl-aptia.pptx](bench/shots/dl-aptia.pptx.png)

**sales-medium.xlsx**

![sales-medium.xlsx](bench/shots/sales-medium.xlsx.png)

**big.pdf**

![big.pdf](bench/shots/big.pdf.png)

**mail-medium.eml**

![mail-medium.eml](bench/shots/mail-medium.eml.png)

**readme-medium.md**

![readme-medium.md](bench/shots/readme-medium.md.png)

**dl-VariousPictures.docx**

![dl-VariousPictures.docx](bench/shots/dl-VariousPictures.docx.png)

**photo-large.jpg**

![photo-large.jpg](bench/shots/photo-large.jpg.png)

### Files

- [`bench/runs.csv`](bench/runs.csv): every measured run (column `Set` says which pass it came from: the full run, the re-runs after the blank-window and Office-helper fixes, and the plugin run). Later passes replace earlier ones for the same file and app.
- [`bench/summary.csv`](bench/summary.csv): the medians per file used on this page.
- [`bench/idle.csv`](bench/idle.csv): idle memory.

The test files are not in the repository. The generated ones come from [`dist/make-bench-test.ps1`](dist/make-bench-test.ps1); the downloaded ones are public samples from the [Apache POI test data](https://github.com/apache/poi/tree/trunk/test-data) (Apache-2.0), Google's [WebP gallery](https://developers.google.com/speed/webp/gallery) and Nokia's [HEIF samples](https://nokiatech.github.io/heif/), prefixed `dl-`.

### Run it yourself

```powershell
# 1. make a folder of test files (Office files need Word, Excel and PowerPoint installed)
powershell -ExecutionPolicy Bypass -File .\dist\make-bench-test.ps1 -Out "D:\Bench Test"
# 2. compare the way this earlier run did (pops windows up; leave the mouse and keyboard alone)
powershell -ExecutionPolicy Bypass -File .\dist\compare-quicklook.ps1 -Folder "D:\Bench Test" -Invoke Pipe -Runs 3 -Plugins AsInstalled -Out "D:\Bench Results"
```

Any folder of your own files works for step 2. Results land in `summary.md`, `runs.csv` and `shots\report.html`; check the screenshots, because a window that shows an error or a file-info card still counts as a window.

**Caveats.** One PC, one disk (a hard disk, but every file was read from the OS cache after the warm-up). QuickLook ran warm, as it does in normal use. qlite's version was a development build. Generated files are synthetic; real documents vary more.
