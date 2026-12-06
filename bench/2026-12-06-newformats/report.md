# New formats: qlite vs QuickLook vs PowerToys Peek (2026-12-06 12:31)

- **qlite** build: main 224a8b6 plus the new picture formats and the font, program and certificate previews (before they were merged). Built with the gnullvm toolchain. sha256 D9C2261FD429C4A69A4BEF77061AC02CA7929BFB12B6815AB3EDCDD5112FAA54.
- **QuickLook** 4.5.0 as installed (no user plugins). **Peek** from PowerToys 0.102.3290.0, per-user, default settings.
- compare-quicklook.ps1 from origin/main 224a8b6: `-Invoke Space -Runs 1 -StableMs 1000 -PauseMs 150 -Plugins AsInstalled -Peek`. That's 1 warm-up and 1 measured run per file per app.
- The Word proofing-dialog watcher ran the whole time and never fired.
- 30 files, one per type. Time is from the Space press until the window stops changing. RAM is the peak private bytes of all the app's processes (qlite's figure includes the Helper).

## Per file

Result: **real** = an actual rendering of the content, **list** = an archive listing, **details** = a parsed details card (version, signer, certificate fields), **info** = a generic file card (name, size, date only), **raw** = binary or source shown as text, **fail** = an error message.

| File | qlite time / RAM | qlite shows | QuickLook time / RAM | QuickLook shows | Peek time / RAM | Peek shows |
|---|---|---|---|---|---|---|
| arial.ttf | 56 ms / 6 MB | real (font sample + details) | 1,257 ms / 351 MB | real | 198 ms / 276 MB | real |
| cambria.ttc | 55 ms / 6 MB | real | 1,222 ms / 373 MB | real | 209 ms / 283 MB | real |
| MaterialIcons-Regular.otf (icon font) | 66 ms / 8 MB | real (glyphs show as T, like QL/Peek) | 1,126 ms / 377 MB | real (same) | 196 ms / 351 MB | real (same) |
| citrix-font.woff | 62 ms / 6 MB | real | 1,212 ms / 361 MB | real | 182 ms / 284 MB | info |
| NVIDIASans-Regular.woff2 | 62 ms / 8 MB | **details only: "Windows couldn't load this font"; family/style names show as boxes** | 1,139 ms / 372 MB | real | 197 ms / 351 MB | info |
| article-image.avif | 314 ms / 19 MB | real | 353 ms / 175 MB | real | 138 ms / 281 MB | real |
| photo.jxr | 233 ms / 20 MB | real | 658 ms / 284 MB | real | 255 ms / 368 MB | real |
| git-for-windows.ico | 51 ms / 7 MB | real | 327 ms / 186 MB | real | 163 ms / 348 MB | real (tiny) |
| diagram.svg | 106 ms / 9 MB | real | 1,101 ms / 357 MB | real | 157 ms / 346 MB | real |
| drawing.emf | 45 ms / 10 MB | real | 263 ms / 195 MB | real | 196 ms / 344 MB | info |
| flux.psd | **didn't settle** | **plain white rectangle** | 408 ms / 209 MB | real (layered UI mock-up) | 182 ms / 346 MB | info |
| skia-sample_1mp.dng | 43 ms / 9 MB | real, but a small (~256 px) embedded preview, not scaled up | 312 ms / 207 MB | real (600×338) | 142 ms / 449 MB | real (small) |
| src.7z | 73 ms / 14 MB | list | 1,252 ms / 270 MB | list | 352 ms / 534 MB | list |
| many.rar | 54 ms / 8 MB | list | 413 ms / 193 MB | fail ("Preview failed") | 230 ms / 349 MB | info |
| src.tar (54 MB) | 62 ms / 9 MB | list | 1,298 ms / 273 MB | fail | 491 ms / 535 MB | list |
| src.tar.gz | 49 ms / 10 MB | list | 341 ms / 228 MB | fail | 591 ms / 532 MB | list |
| src.tar.xz | 60 ms / 18 MB | list | 425 ms / 227 MB | fail | 203 ms / 534 MB | info |
| src.tar.bz2 | 217 ms / 13 MB | list | 448 ms / 227 MB | fail | 178 ms / 537 MB | info |
| server.log.gz | **didn't settle** | list (one entry, server.log 9.5 MB); not the log text | 330 ms / 199 MB | list | 192 ms / 442 MB | list |
| plugin.jar | 64 ms / 9 MB | list | 325 ms / 198 MB | list | 141 ms / 363 MB | list |
| demo.apk (small zip renamed) | 50 ms / 6 MB | list | 332 ms / 182 MB | details (APK card, fields empty) | 195 ms / 285 MB | info |
| README (no extension) | 57 ms / 9 MB | real (text) | 378 ms / 206 MB | real (text) | 297 ms / 451 MB | real (text) |
| blob.unknownext | 53 ms / 6 MB | info ("no preview for unknown file") | 411 ms / 190 MB | raw (binary as text) | 218 ms / 284 MB | info |
| pwsh.exe (signed) | 56 ms / 9 MB | details (version, signature valid, signer, cert) | 385 ms / 196 MB | details (icon, version) | 188 ms / 363 MB | info (icon) |
| shell32.dll | 60 ms / 10 MB | details (with signature) | 371 ms / 199 MB | details | 203 ms / 449 MB | info |
| installer.msi | 55 ms / 8 MB | details (product, version, maker, signature) | 391 ms / 188 MB | details | 215 ms / 349 MB | info |
| test.cer | 50 ms / 9 MB | details (certificate) | 418 ms / 227 MB | details | 195 ms / 508 MB | info |
| test.pem | 49 ms / 9 MB | details | 435 ms / 233 MB | details | 300 ms / 537 MB | raw (PEM text) |
| test.p7b | 62 ms / 9 MB | details | 281 ms / 232 MB | raw (binary as text) | 187 ms / 507 MB | info |
| test.pfx (no password) | 43 ms / 9 MB | **"Password-protected key store, locked"**: wrong, the file has an empty password | 439 ms / 229 MB | details (cert opened) | 182 ms / 530 MB | info |

Real previews (real, list or details counted as useful): **qlite 27 of 30**, QuickLook 23 of 30, Peek 14 of 30.

Idle RAM: qlite Helper 2.3 MB (3.0 MB 6 s after the last preview); QuickLook 85 MB after start and 191 MB after the previews; Peek 70 MB idle and 490 MB after the previews, plus the PowerToys runner at 83 MB.

## Errors and things to look at in qlite

1. **flux.psd renders as a plain white rectangle** and never counted as settled. QuickLook draws its layers. The file's stored composite may well be blank (PSDs saved without "maximize compatibility" have a blank one), so qlite probably needs to fall back to compositing the layers or show the layer thumbnail.
2. **woff2:** Windows refuses the font, so there's no sample text, and the Family and Style names show as boxes. Name decoding looks wrong for this file (the woff2 name table). QuickLook renders this font.
3. **pfx with an empty password** is reported as locked. qlite should try the empty password before saying it's locked. .NET `Export(Pfx)` with no password writes this kind of file, and QuickLook opens it.
4. **server.log.gz** shows an archive listing with one entry rather than the decompressed log text. The listing did appear, but the window was so uniform that the script's blank-frame check counted every frame as blank, so it reports "didn't settle". flux.psd's white frame hit the same check. That part is a measurement artefact, not a hang.
5. **DNG** shows the small embedded preview (about 256 px) at 1:1 in Fit mode, where QuickLook shows a larger one.

## Not covered

- There was no real .apk on the PC, so I used a 394-byte zip renamed .apk.
- No text .otf was found in the obvious places, so the .otf is Material Icons, an icon font.
- C:\Windows\System32\mspaint.exe doesn't exist on this Windows 11 install, so the signed exe is pwsh.exe from PowerShell 7, which carries an embedded signature.
- The certificates were generated in memory with .NET. Nothing was added to the certificate store.

Files here: summary.md, runs.csv, summary.csv, system.txt, idle.csv, SOURCES.md (where each of the 30 files came from), and shots/ with 9 of the 90 screenshots: many.rar, arial.ttf and pwsh.exe in each app. The sample files, the qlite build and the other screenshots stay on the bench PC.
