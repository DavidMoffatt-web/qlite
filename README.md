# qlite

qlite is a small file previewer for Windows, inspired by [QuickLook](https://github.com/QL-Win/QuickLook).
Select a file in Explorer and press Space to see what's in it.

<picture>
  <source media="(prefers-color-scheme: dark)" srcset="assets/screenshots/hero-dark.webp">
  <img alt="qlite previewing a PDF report, a spreadsheet, an email with a picture, and a photo" src="assets/screenshots/hero-light.webp">
</picture>

I wrote it because of how QuickLook behaves on our shared Citrix host. Everyone on the server runs
it, and every preview of an Office document or PDF goes through the Windows preview handlers
(prevhost.exe). That costs around 200 MB per user while a preview is open, and with dozens of people
on one host the RAM balloons.

qlite keeps one small process per user in the background, at a few MB, which only listens for Space.
Each preview runs in its own process and exits when you close it. qlite draws every format itself,
so Word, PowerPoint and Outlook files never load Office or prevhost.

Built with AI assistance, reviewed and tested by me.

## Benchmark

On a Windows 11 PC, over 127 test files of 37 types (Office, PDF, mail, images, text, code), qlite
showed a finished preview in a median 88 ms against QuickLook's 328 ms, using 5 MB of memory against
392 MB. It was faster on every file both could preview. [BENCHMARKS.md](BENCHMARKS.md) has the method,
every file, and where qlite is weaker.

| | qlite | QuickLook 4.5 |
|---|---:|---:|
| Time to preview (median) | 88 ms | 328 ms |
| CPU per preview (median) | 78 ms | 625 ms |
| Peak RAM while previewing (median) | 5 MB | 392 MB |
| Idle | 2.1 MB | 84 to 314 MB |

## What it previews

PDF, Excel and other spreadsheets (xlsx, xls, xlsb, ods, csv), Word (docx, doc, rtf, odt),
PowerPoint (pptx, ppt), Outlook and email messages (msg, eml), pictures (including HEIC and
multi-page TIFF), plain text, Markdown, JSON and XML, zip archives, calendar and contact files,
audio and video (mp3, m4a, wav, flac, wma, mp4, mov, mkv, wmv, avi, webm and more, played with the
decoders Windows already has, on the CPU), and folders. Anything else gets a card with the file's
name, type, size and date.

Office documents won't look exactly as they do in Office. Text, formatting, tables and pictures come
through, and charts and embedded objects show as a labelled box.

## Download

Get the latest zip, `qlite-<version>-win-x64.zip`, from
[Releases](https://github.com/DavidMoffatt-web/qlite/releases/latest). It holds:

- `qlite.exe`, the previewer
- `pdfium.dll`, the PDF engine, which must stay next to `qlite.exe`
- `LICENSE.txt` and `THIRD-PARTY-NOTICES.txt`

qlite runs on 64-bit Windows and needs no installer. Every release zip is built from the tagged
source by [the build workflow](.github/workflows/build.yml) on GitHub's runners.

The exe is not code-signed, so Windows may warn the first time:

- Before you unzip, right-click the zip, choose Properties, tick **Unblock** and press OK. The
  files you extract then won't carry the "downloaded from the internet" mark.
- If you still see "Windows protected your PC", click **More info**, then **Run anyway**.
- On a managed or shared PC (Citrix, RDS), AppLocker or similar rules may block unsigned programs.
  Your IT team can allow `qlite.exe` by its path or file hash.

If you'd rather not run a downloaded exe at all, build it yourself (see Building below).

## Using it

Unzip to a folder of your own, for example `%LOCALAPPDATA%\qlite`, and run `qlite.exe`. It goes
to the tray. From there you can pause it, make it start with Windows, pick a theme, or open the
settings file.

Press Space on a file in Explorer, on the desktop or in an Open/Save dialog to open a preview, and
Space or Esc to close it. While it's open, the arrow keys still move through Explorer and the preview
follows; clicking another file works too. Press P to pin a preview so it stays open while you look
at other files.

Settings in the tray menu opens the settings window: the preview key (click the box and press
the key you want, such as Ctrl+Space or F3), theme, which file types to preview, other file
managers and a few advanced switches. OK saves them and they apply at once. Everything lives in
`%APPDATA%\qlite\settings.toml`, which you can also edit by hand ("Open settings file" in the
window); the window only changes the lines you change and keeps your comments.

To keep qlite portable (on a USB stick, say), put an empty `settings.toml` next to `qlite.exe`:
qlite then reads and writes that file and leaves `%APPDATA%` alone. Previews still keep a
small working folder (and debug logs, if you turn them on) in `%LOCALAPPDATA%\qlite`, and nothing
goes in the registry unless you tick Start with Windows.

Theme (in the tray menu, or `theme` under `[view]` in the settings file) is Follow system, Light or
Dark. Follow system switches open previews as soon as Windows does. In dark mode text, code, CSV,
Markdown, calendar and contact cards, folders, plain spreadsheets and email headers go dark; PDF,
Word and PowerPoint pages, pictures, styled spreadsheets and email bodies keep their own colours.

If QuickLook is running too, both will open a preview, and qlite will tell you once.

### Other file managers (experimental)

qlite can also preview from Everything, File Pilot and One Commander, and from any file manager
that can run a program on the selected file (Total Commander, SpeedCommander, XYplorer, Directory
Opus and others). Each one needs a setting or a custom command. See
[Using qlite with other file managers](docs/file-managers.md) for how to set each one up.

## Files you don't trust

A preview reads the file, so qlite is careful with what a file can ask of it. It never fetches
anything from the network, never follows a link to another computer or drive (a Markdown picture
is shown only when its link is relative to the file), and never deletes your files. Each preview may use at most 1 GB of
memory: a file made to use more ends that preview, and the next Space says it couldn't be
previewed.

Each preview also runs in a sandbox it sets up before it opens the file. It can read your files
but can't create, change or delete them, can't load add-in DLLs or run code from data, and can't
read the clipboard. Windows enforces this, so it holds even if a file manages to take over the
program reading it. What the sandbox does not stop is reading: PDFs are read by pdfium and
pictures by Windows' own codecs, so keep Windows and `pdfium.dll` up to date. If previews stop
working on a computer whose other software has to load into every program, set `sandbox = false`
under `[security]` in the settings file.

## Building

You can build the same zip yourself, either on GitHub or on your own machine.

**On GitHub, with nothing to install**

1. Fork this repo.
2. In your fork, open the Actions tab and enable workflows.
3. Pick **Build**, then **Run workflow**.
4. When the run finishes (a few minutes), download the zip from the run's Artifacts.

The workflow is [.github/workflows/build.yml](.github/workflows/build.yml). It also runs on every
push to main and every pull request here, and builds the zips attached to releases.

**On Linux or WSL (Ubuntu or Debian)**

    sudo apt install gcc-mingw-w64-x86-64 binutils-mingw-w64-x86-64 curl
    curl --proto '=https' -sSf https://sh.rustup.rs | sh -s -- -y
    . "$HOME/.cargo/env"
    rustup target add x86_64-pc-windows-gnu
    git clone https://github.com/DavidMoffatt-web/qlite && cd qlite
    cargo build --release --locked --target x86_64-pc-windows-gnu

The exe is `target/x86_64-pc-windows-gnu/release/qlite.exe`. Put `pdfium.dll` next to it: take
`bin/pdfium.dll` from `pdfium-win-x64.tgz` of the
[bblanchon/pdfium-binaries](https://github.com/bblanchon/pdfium-binaries) release named in
`third_party/pdfium/VERSION` (`BUILD=8179` means release `chromium/8179`).
`third_party/pdfium/SHA256SUMS` has the hashes to check it against.

## Measuring it yourself

    cd dist
    .\bench.ps1 -Files C:\some\file.pdf,C:\some\file.xlsx -Runs 5

This gives the median time to first paint and the peak memory for each file. Use real files,
ideally from the network share your users open them from.

## License

GPL-3.0-or-later, see `LICENSE`.

`THIRD-PARTY-NOTICES.txt` lists the licenses of the Rust crates and the libraries bundled in
`pdfium.dll`.
