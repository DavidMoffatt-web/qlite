# qlite vs QuickLook: preview speed, CPU and memory

Measured on one Windows 11 PC on 2026-12-01 over 127 files of 37 types (generated small, medium and large files plus public real-world samples). Every preview was checked by screenshot; error cards, file-info cards and blank windows are listed as **no preview** and are not counted.

| | qlite | QuickLook 4.5 |
|---|---:|---:|
| Faster on | **122 of 122** files | 0 of 122 |
| Median time to a finished preview | **88 ms** | 328 ms |
| Median CPU per preview | **78 ms** | 625 ms |
| Median peak RAM while previewing (private) | **5 MB** | 392 MB |
| Resident when idle (private) | **2.1 MB** (Helper) | 84 MB after start, 314 MB after the run |

Where qlite is weaker is listed in [its own section](#where-qlite-is-weaker): HEIC memory, and missing graphics in some Office files.

## What is measured

[`dist/compare-quicklook.ps1`](dist/compare-quicklook.ps1) asks each app for a preview the way Explorer's Space key does (qlite: a fresh Viewer process per preview, as its Helper starts one; QuickLook: the `Invoke` message on its own named pipe, so the resident QuickLook.exe does the work) and measures, per file:

- **Time**: from the request until the preview window stops changing on screen. The window is captured about every 30 ms (so times are good to about ±30 ms); *settled* means 1.5 s with no visible change, and the time reported is the last change. A window that is one flat colour is never accepted as a preview, so a blank or still-loading window does not count as finished.
- **CPU**: user + kernel time of the app's processes from the request until settled (plus the 1.5 s quiet period), summed over all cores. Windows counts CPU in 15.6 ms ticks.
- **RAM**: the highest total private bytes of the app's processes while the preview was open. That covers the app's own process tree, processes it starts for the preview (their own peak counters, so short spikes are caught), and helpers it reaches through Windows: `prevhost.exe`, `dllhost.exe`, WebView2, and the hidden Word, Excel and PowerPoint that serve Office preview handlers (already-running ones count with their growth during the preview). Office processes with a visible document window are never counted. For qlite the idle Helper (2.1 MB) is added to each preview.

Each file was previewed once to warm up (so both apps read it from the OS cache) and then 3 times per app, alternating which app went first; medians are reported. QuickLook stayed running between previews, as it does in normal use.

## System

| | |
|---|---|
| Windows | Windows 11 Home 24H2, build 26100.9711 |
| CPU | Intel Core i7-12700 (12 cores, 20 threads) |
| RAM | 64 GB |
| Disk holding the files | 1 TB SATA HDD (7200 rpm) |
| qlite | Viewer built 2026-11-30 (exe sha256 080579136D22…) |
| QuickLook | 4.5.0, no user plugins (a separate run with two plugins is below) |
| Microsoft Office | Microsoft 365, version 16.0.20625 (QuickLook's Office previews use it) |

## Results by file type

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

## QuickLook with plugins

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

## Idle memory

| | Private | Working set |
|---|---:|---:|
| qlite Helper (resident, waits for Space) | 2.1 MB | 12.7 MB |
| QuickLook.exe just after start | 84.1 MB | 110.5 MB |
| QuickLook.exe after the 127-file run | 313.8 MB | 380.6 MB |

A qlite Viewer process exists only while a preview is open and exits when it closes, so after a preview qlite is back to the Helper alone.

## Office previews in QuickLook run inside Word, Excel and PowerPoint

QuickLook's Office viewer (built-in and the native plugin alike) hosts Microsoft Office's own preview handlers, which Windows runs inside hidden `WINWORD.EXE`, `EXCEL.EXE` and `POWERPNT.EXE` processes started through COM, outside QuickLook's process tree. Reproduced on this PC with one file of each kind:

- Word starts on the first doc/docx/rtf preview and **stays running afterwards** (about 160 MB), reused by later previews.
- Excel and PowerPoint start for each preview (150–190 MB) and exit when the preview closes.
- Two of the sample documents are in Russian. For those, the Word behind the preview showed a "Cannot find the proofing tools for Russian" dialog and stayed stuck on it, so the next preview started another Word. Over this session 13 hidden Word processes piled up that way (about 1.3 GB in total); they were closed by hand.

All QuickLook Office numbers on this page include those processes. Without them QuickLook's Office previews looked like about 150 MB; with them it is 400–620 MB.

## No preview

| File | qlite | QuickLook |
|---|---|---|
| big-rtf-body.msg | preview | file-info card (MailViewer crash) |
| dl-bricks.heif | info card (HEVC extension needed) | error (compression not supported) |
| dl-deep-data.xlsx | error card (invalid zip) | COM error from the Excel preview handler |
| rtf-body.msg | preview | file-info card |

## Where qlite is weaker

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

## Every file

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

## Screenshots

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

## Files

- [`bench/runs.csv`](bench/runs.csv): every measured run (column `Set` says which pass it came from: the full run, the re-runs after the blank-window and Office-helper fixes, and the plugin run). Later passes replace earlier ones for the same file and app.
- [`bench/summary.csv`](bench/summary.csv): the medians per file used on this page.
- [`bench/idle.csv`](bench/idle.csv): idle memory.

The test files are not in the repository. The generated ones come from [`dist/make-bench-test.ps1`](dist/make-bench-test.ps1); the downloaded ones are public samples from the [Apache POI test data](https://github.com/apache/poi/tree/trunk/test-data) (Apache-2.0), Google's [WebP gallery](https://developers.google.com/speed/webp/gallery) and Nokia's [HEIF samples](https://nokiatech.github.io/heif/), prefixed `dl-`.

## Run it yourself

```powershell
# 1. make a folder of test files (Office files need Word, Excel and PowerPoint installed)
powershell -ExecutionPolicy Bypass -File .\dist\make-bench-test.ps1 -Out "D:\Bench Test"
# 2. compare (pops windows up; leave the mouse and keyboard alone)
powershell -ExecutionPolicy Bypass -File .\dist\compare-quicklook.ps1 -Folder "D:\Bench Test" -Runs 3 -Plugins AsInstalled -Out "D:\Bench Results"
```

Any folder of your own files works for step 2. Results land in `summary.md`, `runs.csv` and `shots\report.html`; check the screenshots, because a window that shows an error or a file-info card still counts as a window.

**Caveats.** One PC, one disk (a hard disk, but every file was read from the OS cache after the warm-up). QuickLook ran warm, as it does in normal use. qlite's version was a development build. Generated files are synthetic; real documents vary more.
