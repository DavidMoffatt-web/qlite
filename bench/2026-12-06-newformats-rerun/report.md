# qlite rerun of the 5 fixed new-format files (2026-12-06)

qlite only, built from private main 2e6ad4d (exe sha256 13194C140B33...). Same PC and same
settings as `bench/2026-12-06-newformats`: Space in Explorer, 1 run after 1 warm-up,
settle = no change for 1000 ms, pause 150 ms. Script: `dist/compare-quicklook.ps1` from main,
with `-SkipQuickLook` and no `-Peek`.

| File | Before: time / peak private | Now: time / peak private | What it shows now |
|---|---|---|---|
| flux.psd | didn't settle (552 blank frames) / 10.2 MB | 72 ms / 7.9 MB | The composited image (was blank) |
| NVIDIASans-Regular.woff2 | 62 ms / 8.4 MB | 40 ms / 5.9 MB | Readable names (style, version, designer, copyright) and font samples, Latin and Cyrillic, 12-72 pt |
| test.pfx | 43 ms / 9.2 MB | 35 ms / 6.9 MB | Opens: 1 certificate, 1 private key (never shown), cert details and thumbprints (was "locked") |
| server.log.gz | didn't settle (543 blank frames) / 8.9 MB | 62 ms / 9.5 MB | The log text (was blank) |
| skia-sample_1mp.dng | 43 ms / 9.4 MB | 35 ms / 6.8 MB | Larger picture: about 600x338 in the window (was about 256x144); a bit soft, as it is the embedded preview scaled up |

All five settled with 0 blank frames this time. The two earlier "didn't settle" results (psd, log.gz)
were real blank previews, not just the blank-frame check: the window stayed empty.

Idle: Helper 2.3 MB private before; 6.9 MB just after the last preview; 2.9 MB 6 s later.

Times are one run each, so treat small differences as noise. Screenshots are in `shots/`.
