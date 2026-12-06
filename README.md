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
Each preview runs in its own process, which waits hidden for 5 seconds after you close it (in case
you press Space again) and then exits. qlite draws every format itself, so Word, PowerPoint and
Outlook files never load Office or prevhost.

Built with AI assistance, reviewed and tested by me.

## Benchmark

On a Windows 11 PC, 127 test files of 37 types (Office, PDF, mail, images, text, code, up to 300 MB)
were opened from File Explorer in qlite, QuickLook and PowerToys Peek. qlite was faster than QuickLook
on every file both previewed and faster than Peek on all but two HEIC photos, using a fraction of the
memory. [BENCHMARKS.md](BENCHMARKS.md) has results by file type, every file, the method, and where qlite is weaker. A shorter run over the newer formats (archives, fonts, programs, certificates, more pictures) is there too: qlite gave a useful preview of 29 of 30 files, QuickLook 23 and Peek 14.

| | qlite | QuickLook 4.5 | PowerToys Peek |
|---|---:|---:|---:|
| Key press to finished preview (median) | 42 ms | 377 ms | 233 ms |
| Peak RAM while previewing (median) | 9 MB | 354 MB | 1.25 GB |
| CPU per preview (median) | 16 ms | 922 ms | 578 ms |
| Resident after all the previews | 2.2 MB | 313 MB | 2.07 GB |

qlite keeps a closed preview's process hidden for 5 seconds and reuses it. In this test every key
press came within those 5 seconds; the first preview after a pause takes about 20 ms longer. Large
single-image HEIC photos were qlite's weak spot in this run: up to 2.2 GB while decoding. Since
0.1.4 that decode uses two threads and is capped at 1.5 GB; in a separate test the same 45-megapixel
photo peaked at 1.4 GB.

## What it previews

PDF, Excel and other spreadsheets (xlsx, xls, xlsb, ods, csv), Word (docx, doc, rtf, odt),
PowerPoint (pptx, ppt), Outlook and email messages (msg, eml), pictures (including HEIC, AVIF,
WebP, multi-page TIFF, icons, WMF/EMF and JPEG XR), camera RAW (the JPEG the camera stores
inside: cr2, cr3, nef, arw, dng, raf, rw2 and more), Photoshop (psd, psb), SVG drawings, plain text, Markdown, JSON and XML, archives (the list of files inside a zip,
7z, rar, tar, gz, xz or bz2, and zip-based packages such as jar, apk, nupkg, vsix, whl and msix),
calendar and contact files, fonts (ttf, otf, ttc, woff, woff2, with samples drawn in the font),
programs and installers (exe, dll, msi: version, maker and who signed them, never run),
certificates (cer, crt, pem, p7b, pfx),
audio and video (mp3, m4a, wav, flac, wma, mp4, mov, mkv, wmv, avi, webm and more, played with the
decoders Windows already has, on the CPU), and folders. A file of any other type that starts like text (README, Makefile, .bashrc, .vue)
shows as text. Anything else gets a card with the file's name, type, size and date.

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
Markdown, calendar, contact, font, program and certificate cards, folders, plain spreadsheets and email headers go dark; PDF,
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
memory (1.5 GB for the separate process that decodes HEIC photos): a file made to use more ends that preview, and the next Space says it couldn't be
previewed.

Each preview also runs in a sandbox it sets up before it opens the file. It can read your files
but can't create, change or delete them, can't load add-in DLLs or run code from data, and can't
read the clipboard. Windows enforces this, so it holds even if a file manages to take over the
program reading it. What the sandbox does not stop is reading: PDFs are read by pdfium and
pictures by Windows' own codecs, so keep Windows and `pdfium.dll` up to date. If previews stop
working on a computer whose other software has to load into every program, set `sandbox = false`
under `[security]` in the settings file.

## Updates and privacy

When the settings window opens, qlite asks github.com for the newest release number (one plain
request that sends nothing about you or your files) and, if there is a newer one, offers **Update now** on the
About tab. That is the only network use: previews and the tray never go online. To switch it off,
untick "Check for updates when Settings opens" on the About tab, or set `check = false` under
`[updates]` in the settings file. Update now downloads the release zip and its `SHA256SUMS.txt`,
refuses the zip unless the checksum matches, and replaces only `qlite.exe`, `pdfium.dll` and the two
text files. It needs a folder you can write to; otherwise the About tab links the release page.
On a shared host the administrator updates the shared copy instead (see For administrators).

## For administrators

On a shared host (Citrix, RDS) you can install one copy that users can read but not change, start
it for every user, set some settings for everyone, and update it yourself. Copies that users keep
in their own folders work as described above, with Update now.

**Install.** Unzip the release into a folder users have only read access to, such as
`C:\Program Files\qlite` (or a read-only share), and start it for each user from the machine's Run
key:

    reg add HKLM\Software\Microsoft\Windows\CurrentVersion\Run /v qlite /d "\"C:\Program Files\qlite\qlite.exe\""

Each user then gets their own Helper in their session, with their own settings in
`%APPDATA%\qlite\settings.toml`. On a copy users can't write to, Update now says it can't update
here, so you'll usually want the update check off for everyone (below).

**Settings for everyone.** If `%ProgramData%\qlite\settings.toml` exists, qlite reads it in the
Helper, in every Preview and in the settings window. Any user can create files in `%ProgramData%`,
so qlite only honours the file when both the `qlite` folder and the file are owned by an
administrator (Administrators, SYSTEM or TrustedInstaller) and neither is a link. Create the folder
and the file yourself from an administrator prompt or an elevated editor, and check that ordinary
users can read them but not change them (`icacls "%ProgramData%\qlite"`); a file or folder made by
anyone else is ignored (with `--debug`, the log says so). It has the same format as a user's file, and
any key it sets overrides the user's value; keys it doesn't have stay the user's. For example:

    [updates]
    check = false

    [security]
    sandbox = true

In the settings window the controls for these keys are greyed out, and each tab that has one says
"Some settings are set by your administrator." qlite never writes or creates this file, and never
writes your values into a user's file. Make sure users can read it (the default permissions of
`%ProgramData%` usually allow that). A line it can't read is skipped and the rest still apply; the
`[window]` section is ignored. Changes reach a running Helper when it next starts or the user
saves in the settings window, and each Preview when it opens.

With `check = false` there, qlite makes no network request at all (the Preview and the Helper
never did), and the About tab says "Updates are managed by your administrator."

**Updating.** Run this from an administrator command prompt:

    "C:\Program Files\qlite\qlite.exe" --admin-update \\server\share\qlite-0.2.0-win-x64.zip

Download the release zip and its `SHA256SUMS.txt` from the release page into the same folder (local
or a share). qlite refuses the zip unless `SHA256SUMS.txt` is beside it, lists it and matches.
Without a zip path, `--admin-update` downloads the newest release from GitHub and checks it the
way Update now does. Either way it installs into the folder `qlite.exe` is in, prints each step,
and does not ask for elevation: if the folder isn't writable it says "Can't write to <folder>. Run
this from an administrator command prompt." and exits with 2.

`qlite.exe` has no console of its own, so cmd.exe doesn't wait for it. To see the whole output and
the exit code, run it like this:

    start /wait "" "C:\Program Files\qlite\qlite.exe" --admin-update \\server\share\qlite-0.2.0-win-x64.zip
    echo %errorlevel%

In PowerShell, `(Start-Process -Wait -NoNewWindow -PassThru "C:\Program Files\qlite\qlite.exe" -ArgumentList '--admin-update').ExitCode`
does the same.

The old version stays as `qlite.exe.old` and `pdfium.dll.old`: exactly one previous version, which
the next update replaces. qlite deletes no file of yours: an update renames and replaces only its own
files. It overwrites an existing `.old` only if it is a program (starts with `MZ`), and otherwise
stops before changing anything; it replaces `LICENSE.txt` and `THIRD-PARTY-NOTICES.txt` only when
they are qlite's own (or absent) and says so when it leaves one alone. The two program files are
swapped first and the text files after, so a failed update changes none of them. While an update
or rollback runs it holds an empty file `qlite-update.lock` in the folder (left there afterwards,
qlite never deletes it); a second update at the same time stops with "another update is
running".

Running Helpers move over by themselves. Each one watches the folder `qlite.exe` is in, and when
it becomes a different file it waits for 2 seconds of quiet and for the user's Previews to close,
starts the new `qlite.exe`, and exits. Nobody has to sign out. Previews that were open keep running
from the old files until they close; if one is still open when you update again, the update
stops with "in use" and you try again in a minute. On a network share that doesn't deliver change
notifications, Helpers move over the next time they start.

**Rolling back.**

    "C:\Program Files\qlite\qlite.exe" --admin-update --rollback

swaps `qlite.exe.old` and `pdfium.dll.old` back in. The version you rolled back from becomes the
`.old` one, so running it again returns to it. It refuses if there is no `.old` pair. Helpers
follow it the same way.

**Exit codes.** 0 done; 1 arguments that don't go together (a zip and `--rollback`); 2 the folder
isn't writable; 3 the zip or its `SHA256SUMS.txt` is missing, doesn't match or isn't a release;
4 the download from GitHub failed; 5 the files couldn't be swapped (anything moved was put back) or
this copy isn't named `qlite.exe`; 6 `--rollback` with no previous version; 7 GitHub's latest release is
older than this copy, so nothing was installed (with the same version, `--admin-update` says it is
already up to date and exits 0; to go back on purpose use `--rollback` or a zip of that release).

**Log.** Every `--admin-update` and `--rollback` appends one tab-separated line to
`%ProgramData%\qlite\update.log` when that folder is already an administrator's (see above) or
when the update runs elevated and creates it. Otherwise (a non-elevated administrator account, or a
folder someone else made) it writes `qlite-update.log` beside `qlite.exe` instead, and never
creates `%ProgramData%\qlite`. A line holds: UTC time, user name,
`update` or `rollback`, `from -> to` (a rollback's target is just `previous`), the zip path or
`GitHub`, and `ok` or why not. qlite never removes lines from it.

qlite deletes its `.old` files only after a user's own Update now. An administrator's update
leaves them for `--rollback`, wherever the Helper runs. Running a Helper elevated on a shared copy
isn't supported.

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
