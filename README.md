# qlite

**A small, fast file previewer for Windows.** Select a file in Explorer, press <kbd>Space</kbd>, and see
what's in it. Inspired by [QuickLook](https://github.com/QL-Win/QuickLook), built to stay light on
shared hosts.

<a href="https://apps.microsoft.com/detail/9N6T4GPWXMWF"><img src="https://get.microsoft.com/images/en-us%20dark.svg" width="200" alt="Get it from Microsoft"></a>

<picture>
  <source media="(prefers-color-scheme: dark)" srcset="assets/screenshots/hero-dark.webp">
  <img alt="qlite previewing a PDF report, a spreadsheet, an email with a picture, and a photo" src="assets/screenshots/hero-light.webp">
</picture>

## Why qlite

I wrote it because of how QuickLook behaves on our shared Citrix host. Every preview of an Office
document or PDF went through the Windows preview handlers (prevhost.exe), at around 200 MB per user
while a preview is open. With many users on a host, the RAM balloons.

qlite keeps one small process per user in the background, at a few MB, which only listens for the
preview key. Each preview runs in its own process and draws the file itself, so Word, PowerPoint and
Outlook files never load Office or prevhost.

Built with AI assistance, reviewed and tested by me.

## Highlights

- **Fast.** A median of 39 ms from key press to finished preview in [our benchmark](BENCHMARKS.md).
- **Light.** A few MB in the background and 10 MB median while previewing. No GPU needed.
- **No Office required.** Word, Excel, PowerPoint, Outlook and PDF files are drawn by qlite itself.
- **Careful with files.** Previews run in a sandbox, never go online and never change or delete
  your files. See [Security and privacy](docs/security-and-privacy.md).
- **Works where you are.** Explorer, the desktop, Open/Save dialogs, and (experimental) other
  [file managers](docs/file-managers.md).
- **Ready for shared hosts.** One read-only copy for everyone, settings an administrator can lock,
  and updates without signing users out. See [Installing on a shared host](docs/shared-host.md).

## Benchmark

All three previewers, one after the other on the same Windows 11 PC on 2026-12-15, each opening the
174 files of our benchmark set (Office, PDF, mail, pictures, text, archives, plus newer types such as
code, notebooks, SQLite, epub, disc images and torrents) from File Explorer:

| | qlite 0.3.0 | QuickLook 4.5 | PowerToys Peek 0.102 |
|---|---:|---:|---:|
| Files with a real preview (of 174) | **160** | 154 | 136 |
| Key press to finished preview (median) | **39 ms** | 336 ms | 221 ms |
| Peak RAM while previewing (median) | **10 MB** | 537 MB | 1.74 GB |
| Resident after all the previews | **3.5 MB** | 283 MB | 2.82 GB |

Each median is over the files that app really previewed, less 8 audio and video files (a clip that
plays only settles when it ends). File cards, error messages and files shown as source text don't
count; every preview was checked by screenshot. "Resident" is after the 117-file main set. qlite 0.3.0
runs every preview in a locked-down Windows AppContainer; that cost no time and about 1 MB against the
same test of an older qlite. CPU time is left out this time: for QuickLook and Peek the script counted
their resident process's CPU since it started rather than per preview (qlite's median was 16 ms, as
before). On the 126 files all three really previewed, qlite was the fastest on all
but two (a 12-megapixel HEIC photo and a 10-bit AVIF, where Peek was quicker) and used the least memory on all
but one.

That one is qlite's weak spot: a 45-megapixel HEIC photo takes 1.46 GB while it decodes. Without extra
codecs from the Microsoft Store, Windows can't play ogg, opus, flv, ogv or aiff in a desktop program,
and HTML files and very large Markdown files are shown as source. [BENCHMARKS.md](BENCHMARKS.md) has the
method, every file, and [where qlite is weaker](BENCHMARKS.md#where-qlite-is-weaker).

## What it previews

| Kind | Formats |
|---|---|
| Documents | PDF, Word (docx, doc, rtf, odt), PowerPoint (pptx, ppt), OpenDocument slides (odp), e-books (epub), Jupyter notebooks (ipynb) |
| Spreadsheets and data | xlsx, xls, xlsb, ods, csv, SQLite databases (sqlite, db: the tables and their first rows) |
| Email | Outlook msg, eml |
| Pictures | jpg, png, gif, bmp, HEIC, AVIF, WebP, multi-page TIFF, icons, WMF/EMF, JPEG XR, SVG, Illustrator (ai), EPS (the preview saved in it), Photoshop (psd, psb), camera RAW (cr2, cr3, nef, arw, dng, raf, rw2 and more) |
| Audio and video | mp3, m4a, wav, flac, wma, ogg, opus, aiff, mp4, mov, mkv, wmv, avi, webm, mpg, ts, flv and more, using the decoders Windows already has (and qlite's own for AV1 and VP9 where Windows has none), on the CPU |
| Text and code | plain text, Markdown, JSON, XML, source code coloured in about 20 languages, and any file that starts like text (README, Makefile, .bashrc) |
| Archives | the files inside zip, 7z, rar, tar, gz, xz, bz2, disc images (iso), and zip-based packages (jar, apk, nupkg, vsix, whl, msix), as a folder tree; click a file (in anything but rar) to preview it there, or Ctrl/Shift+click files and folders and copy them out with Copy to… |
| Other | fonts (ttf, otf, ttc, woff, woff2), programs and installers (exe, dll, msi: version, maker and signer, never run), certificates (cer, crt, pem, p7b, pfx), torrents (name, size, info hash, trackers and files), calendar and contact files, folders |

Anything else gets a card with the file's name, type, size and date. Office documents won't look
exactly as they do in Office: text, formatting, tables and pictures come through, while charts and
embedded objects show as a labelled box.

## Get started

The easiest way is [qlite on the Microsoft Store](https://apps.microsoft.com/detail/9N6T4GPWXMWF).
The Store copy is signed, starts with Windows and updates itself. It can lag a few days behind a new
release while the Store checks it.

Or use the zip, which also suits a portable copy or a shared host:

1. Download `qlite-<version>-win-x64.zip` from
   [Releases](https://github.com/DavidMoffatt-web/qlite/releases/latest).
2. Right-click the zip, choose **Properties**, tick **Unblock** and press OK.
3. Unzip it to a folder of your own, for example `%LOCALAPPDATA%\qlite`. Keep `pdfium.dll` next to
   `qlite.exe`.
4. Run `qlite.exe`. It goes to the tray. Choose **Start with Windows** there to keep it running.

qlite runs on 64-bit Windows and needs no installer. Release zips are built from the tagged source
by [the build workflow](.github/workflows/build.yml) on GitHub's runners. The exe is not code-signed,
so see the [FAQ](#faq) if Windows warns you.

Installing for many users on Citrix or RDS? Follow [Installing on a shared host](docs/shared-host.md).

## Shortcuts

| Key | Action |
|---|---|
| <kbd>Space</kbd> | Open the preview, or close it (the key can be changed in Settings, or set to show the preview only while held) |
| <kbd>Esc</kbd> | Close the preview, even a pinned one |
| <kbd>↑</kbd> <kbd>↓</kbd> <kbd>←</kbd> <kbd>→</kbd> or a click | Move to another file in Explorer; the preview follows |
| <kbd>P</kbd> | Pin the preview, so it stays open while you look at other files |
| <kbd>F</kbd> | Switch between fill and fit |
| <kbd>W</kbd> | Wrap long lines in text, or let them run off the side (<kbd>Shift</kbd>+<kbd>Wheel</kbd> scrolls sideways) |
| <kbd>Ctrl</kbd>+<kbd>Wheel</kbd> | Zoom; drag to pan when zoomed |
| <kbd>Ctrl</kbd>+<kbd>A</kbd>, <kbd>Ctrl</kbd>+<kbd>C</kbd> | Select and copy text |
| <kbd>Enter</kbd> | Play or pause audio and video |
| <kbd>F5</kbd> | Reload the file |

## Documentation

- [Settings](docs/settings.md): the settings window and file, preview key, theme, portable mode
- [Installing on a shared host](docs/shared-host.md): Program Files copy, settings for everyone, admin updates and rollback
- [Other file managers](docs/file-managers.md): Everything, File Pilot, One Commander, Directory Opus, RustyFiles, Arke, Total Commander and others
- [Security and privacy](docs/security-and-privacy.md): the sandbox, memory limits, the update check
- [Privacy policy](PRIVACY.md): what qlite stores and sends (nothing about you)
- [Building from source](docs/building.md): on GitHub or Linux/WSL, and measuring it yourself
- [Benchmarks](BENCHMARKS.md): qlite vs QuickLook and PowerToys Peek, in full

## FAQ

**Windows says "Windows protected your PC".**
qlite isn't code-signed. Click **More info**, then **Run anyway**. Unblocking the zip before you
unzip it (step 2 above) usually avoids the warning. On a managed PC, AppLocker or similar rules may
block unsigned programs; your IT team can allow `qlite.exe` by its path or file hash. Or
[build it yourself](docs/building.md).

**Do I need Office installed?**
No. qlite reads Office, Outlook and PDF files itself.

**Does it go online?**
Only when the settings window opens, to ask github.com for the newest version number. Previews and
the tray never do. You can turn that check off. The Microsoft Store copy never goes online. See [Security and privacy](docs/security-and-privacy.md).

**Can I run it alongside QuickLook?**
Yes, but both will open a preview when you press Space, and qlite tells you so once. Change qlite's
preview key in Settings (Ctrl+Space or F3, for example) to keep both.

**Can I keep it on a USB stick?**
Yes. Put an empty `settings.toml` next to `qlite.exe` and qlite keeps its settings there. See
[Settings](docs/settings.md#portable).

**How do I update?**
Settings > About shows when a new version is out and offers **Update now**. On a shared host the
administrator updates the shared copy with `--admin-update`. The Microsoft Store updates its own copy.

**How do I uninstall it?**
A Store copy uninstalls like any app, from Settings > Apps, which also removes its settings. For
the zip, untick **Start with Windows** in the tray, choose **Exit**, and delete the folder you unzipped it
to. Your settings are in `%APPDATA%\qlite`, logs in `%LOCALAPPDATA%\qlite` and a small working folder
in `%USERPROFILE%\AppData\LocalLow\qlite`; delete those too if you like.

## License

GPL-3.0-or-later, see `LICENSE`. `THIRD-PARTY-NOTICES.txt` lists the licenses of the Rust crates
and the libraries bundled in `pdfium.dll`.
