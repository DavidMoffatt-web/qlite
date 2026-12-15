# qlite 0.2.1 stable vs 0.2.2-beta.142 (AppContainer on): interleaved bench, 2026-12-15

**Status:** finished. Files done: 174 of 174 (started 05:06, updated 05:15:44).

- **stable**: `bench\beta-vs-stable-1215\stable\qlite.exe` 0.2.1, sha256 D9B896AC3161A54F58D8F3918C1E85D922431AB301264106CB787317E88BE443
- **beta**: `bench\beta-vs-stable-1215\beta\qlite.exe` 0.2.2-beta.142, sha256 37EF973057568C530E3C0215DA1776472DB3B1AE72C7ED36AC258725495E356D
- **Method:** Space pressed in Explorer (compare-quicklook.ps1 measuring code), qlite only. Per file: stable and beta back to back, alternating which goes first; before each build's turn every qlite.exe is stopped and that build's Helper started fresh with `--debug`. 1 warm-up + 3 runs, StableMs 1000, PauseMs 150, TimeoutMs 20000. Corpus bench\corpus (all 174 files of manifest.csv; A = round-7 A + Adl, B = B + Bdl, C), in round-robin order by type.
- **Columns:** Time = Space press until the preview stops changing (ms). Peak RAM = peak private bytes of the Helper plus everything under it (Viewer, contained Viewer, decoders), MB. CPU = all cores, ms. Helper after = the Helper's own private bytes after the file's runs.
- **Container (beta):** 174 beta files logged container true (144 in the first session, 30 in the second), 0 false, 0 with no spawn logged.

## Medians over the 174 files both builds previewed (shown and settled)

| Build | Time ms | Peak RAM MB | CPU ms | Helper idle MB | Helper after MB |
|---|---:|---:|---:|---:|---:|
| stable | 42.4 | 6 | 15.6 | 2.5 | 3.2 |
| beta | 44.2 | 6.2 | 15.6 | 2.7 | 3.4 |

Beta faster on 80 of 174 files. Median per-file difference (beta minus stable): time 0.299999999999997 ms, peak RAM 0.100000000000001 MB, CPU 0 ms.

## Biggest per-file time differences (|beta - stable| >= 15 ms and >= 20 %)

| Set | File | Stable ms | Beta ms | Stable MB | Beta MB |
|---|---|---:|---:|---:|---:|
| A | dl-bricks.heif | 196.6 | 257.7 | 8.8 | 11.9 |
| A | orders-small.tsv | 38.9 | 74.3 | 5.6 | 5.8 |
| A | readme-small.md | 33.2 | 60.6 | 5.6 | 5.8 |
| A | photo-large.bmp | 91.4 | 118.4 | 9.2 | 9.5 |
| B | test.pfx | 34.4 | 59.5 | 5.6 | 5.7 |
| C | silent.ogg | 35.6 | 59.9 | 6.1 | 6.2 |
| C | sample.sql | 59.8 | 36.1 | 5.5 | 5.7 |
| C | silent.opus | 58.7 | 35.4 | 6.1 | 6.2 |
| B | server.log.gz | 49.3 | 71.8 | 9.7 | 9.8 |
| A | notes-medium.txt | 35.1 | 57.2 | 5.6 | 5.8 |
| A | data-small.json | 55.7 | 35.1 | 5.7 | 5.7 |
| A | dl-KEY02.pptx | 95.5 | 75.1 | 18.2 | 18.4 |
| A | dl-ConditionalFormattingSamples.xls | 55.3 | 75.2 | 6.1 | 6.3 |
| A | page-large.html | 54.3 | 34.5 | 5.6 | 5.7 |
| B | blob.unknownext | 31.6 | 50.9 | 5.5 | 5.6 |

## By type (medians over comparable files)

| Type | Files | Stable ms | Beta ms | Stable MB | Beta MB |
|---|---:|---:|---:|---:|---:|
|  | 1 | 38.1 | 38.3 | 5.5 | 5.7 |
| 7z | 1 | 55.4 | 58.6 | 10.4 | 10.8 |
| aiff | 1 | 36.5 | 39.2 | 6 | 6.2 |
| apk | 1 | 42 | 42.3 | 5.5 | 5.6 |
| avif | 1 | 240.7 | 249.7 | 23.6 | 23.8 |
| bmp | 3 | 56.5 | 56.3 | 9.2 | 9.5 |
| bz2 | 1 | 529.6 | 545 | 9.7 | 9.9 |
| cer | 1 | 39.5 | 46 | 5.5 | 5.7 |
| cs | 1 | 42.7 | 40.6 | 5.5 | 5.6 |
| csv | 3 | 38.4 | 36.3 | 5.8 | 5.7 |
| db | 2 | 37.3 | 46.15 | 5.5 | 5.8 |
| diff | 1 | 39.9 | 37.8 | 5.5 | 5.7 |
| dll | 1 | 66.3 | 63.1 | 7.5 | 6.9 |
| dng | 1 | 52.5 | 61.7 | 7.3 | 7.7 |
| doc | 6 | 41.15 | 49.25 | 6.05 | 6.15 |
| docx | 5 | 45.2 | 55 | 7.3 | 7.3 |
| emf | 1 | 45.6 | 44.5 | 11.8 | 8.8 |
| eml | 3 | 43.9 | 43.7 | 5.8 | 6.2 |
| epub | 1 | 42.3 | 44.2 | 8.1 | 8.1 |
| exe | 1 | 43.3 | 43.7 | 6.9 | 7 |
| flv | 1 | 44 | 41.8 | 6.2 | 6.1 |
| gif | 3 | 62.8 | 66.2 | 9.6 | 9.7 |
| gz | 2 | 59.9 | 65 | 8.05 | 8.1 |
| heic | 2 | 565.7 | 603.6 | 849 | 855.4 |
| heif | 1 | 196.6 | 257.7 | 8.8 | 11.9 |
| html | 3 | 37.9 | 34.5 | 5.6 | 5.7 |
| ico | 1 | 37 | 43 | 6 | 6.2 |
| ics | 3 | 35.4 | 37.4 | 6 | 6.1 |
| img | 1 | 40.8 | 41.1 | 5.5 | 5.6 |
| ini | 3 | 37.4 | 41.8 | 5.5 | 5.7 |
| ipynb | 1 | 43.8 | 42.7 | 7.7 | 7.8 |
| iso | 1 | 40.4 | 38.6 | 5.5 | 5.6 |
| jar | 1 | 38.2 | 39.4 | 5.5 | 5.7 |
| jpg | 3 | 51.5 | 49.5 | 9.1 | 9.4 |
| json | 3 | 41 | 35.7 | 5.8 | 6 |
| jxr | 1 | 149.5 | 145.5 | 15 | 17 |
| log | 3 | 33.1 | 35.8 | 5.5 | 6.2 |
| m2ts | 1 | 8919.7 | 8920.9 | 112 | 109.8 |
| md | 3 | 39.8 | 44.1 | 5.6 | 5.8 |
| mpg | 1 | 8255.2 | 8248.5 | 61.8 | 61.8 |
| msg | 3 | 86.5 | 71.7 | 10.5 | 10.1 |
| msi | 1 | 41.3 | 57.5 | 6.8 | 6.7 |
| odp | 1 | 50.3 | 48.6 | 7.4 | 9.6 |
| ods | 2 | 61.95 | 58.85 | 10 | 9.3 |
| odt | 2 | 40 | 37.5 | 6.65 | 6.65 |
| ogg | 1 | 35.6 | 59.9 | 6.1 | 6.2 |
| ogv | 1 | 51.2 | 34.9 | 6.2 | 6.2 |
| opus | 1 | 58.7 | 35.4 | 6.1 | 6.2 |
| otf | 1 | 47.9 | 44.3 | 6.4 | 6.4 |
| p7b | 1 | 38.6 | 39.7 | 5.5 | 5.7 |
| pdf | 3 | 38.4 | 36.6 | 8.3 | 8.3 |
| pem | 1 | 36.6 | 54.5 | 5.5 | 5.8 |
| pfx | 1 | 34.4 | 59.5 | 5.6 | 5.7 |
| png | 3 | 55.1 | 50.9 | 9.3 | 9.6 |
| ppt | 5 | 52.5 | 39.3 | 5.8 | 5.9 |
| pptx | 6 | 60.85 | 60.85 | 7.25 | 7.35 |
| ps1 | 1 | 33.4 | 35.3 | 5.5 | 5.7 |
| psd | 1 | 80.7 | 74.9 | 7.6 | 7.8 |
| py | 4 | 35.1 | 37.95 | 5.7 | 5.75 |
| rar | 1 | 41.9 | 36.8 | 5.9 | 6 |
| rs | 4 | 37.1 | 36.3 | 5.55 | 5.75 |
| rtf | 3 | 40 | 39 | 6 | 6 |
| sql | 1 | 59.8 | 36.1 | 5.5 | 5.7 |
| sqlite | 1 | 37 | 32.9 | 5.5 | 5.8 |
| svg | 1 | 61 | 56.9 | 9.2 | 9.4 |
| tar | 1 | 66.4 | 65.6 | 5.9 | 6.1 |
| tif | 3 | 112.4 | 101.6 | 10.9 | 10.9 |
| toml | 1 | 36.3 | 36.4 | 5.6 | 5.6 |
| torrent | 1 | 35.4 | 35.2 | 5.6 | 5.7 |
| ts | 2 | 4135.45 | 4135.15 | 62.1 | 61.95 |
| tsv | 3 | 38.9 | 38.7 | 5.7 | 5.9 |
| ttc | 1 | 50.5 | 49 | 6 | 6.4 |
| ttf | 1 | 50.2 | 53.5 | 6 | 6.2 |
| txt | 3 | 39.3 | 46.2 | 5.6 | 5.7 |
| unknownext | 1 | 31.6 | 50.9 | 5.5 | 5.6 |
| vcf | 3 | 40.4 | 50.5 | 6.4 | 6.4 |
| webp | 7 | 64.8 | 64.3 | 7.6 | 7.8 |
| woff | 1 | 48.9 | 48.2 | 5.9 | 6.1 |
| woff2 | 1 | 45.7 | 41.2 | 5.9 | 5.9 |
| xls | 4 | 51 | 60.8 | 6.45 | 6.55 |
| xlsb | 2 | 37.35 | 39.15 | 8.95 | 8.8 |
| xlsx | 5 | 62.9 | 59.6 | 6.1 | 6.1 |
| xml | 3 | 37.9 | 37.9 | 5.7 | 5.9 |
| xz | 1 | 136.5 | 140 | 14.4 | 14.5 |
| yaml | 4 | 35.5 | 36.45 | 5.5 | 5.7 |
| zip | 2 | 37.5 | 44.95 | 5.55 | 5.7 |

## Failures and look-differences

None so far.

Raw rows: runs.csv (one per measured run). Per-file medians: files.csv. Final frames: shots\.

