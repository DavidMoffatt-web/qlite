# Settings

## The settings window

Choose **Settings** in the tray menu. The window has tabs for the preview key, theme, which file
types to preview, [other file managers](file-managers.md), a few advanced switches, and About
(version and updates). Press OK to save; changes apply at once.

## The settings file

Everything lives in `%APPDATA%\qlite\settings.toml`. **Open settings file** in the settings window
opens it in your editor. The window only changes the lines you change and keeps your comments.

When you edit the file by hand, most changes apply to the next preview. File types, the preview
key and the file manager switches apply the next time qlite starts (tray > **Exit**, then start it
again). A value qlite can't read falls back to its default, and the tray says so once.

A new file lists every setting with a comment saying what it does. The main sections:

| Section | What it holds |
|---|---|
| `[types]` | One switch per kind of file. `false` leaves that type alone: Space on it does nothing. |
| `[sheet]` | The most rows (`max_rows`, 5000) and columns (`max_cols`, 60) a spreadsheet or CSV shows. |
| `[view]` | `theme`, and whether each kind of preview starts in fill or fit. |
| `[media]` | `autoplay`: whether audio and video start playing as soon as the preview opens. `volume`: how loud they play, 0 to 100; the volume slider in a preview sets it, so the next file plays as loud. |
| `[program]` | `hash`: work out a program's or installer's SHA-256 on its card and compare it with a `SHA256SUMS` or `<name>.sha256` file next to it (off by default; it reads the whole file). `virustotal`: a link that opens VirusTotal's page for that hash in the browser (off by default). |
| `[keys]` | `preview`: the key that opens and closes a preview. |
| `[apps]` | [Other file managers](file-managers.md) (experimental). |
| `[preview_pane]` | `types`: qlite in Outlook's and File Explorer's own preview pane: `"off"` (the default), `"markdown"` or `"all"`. See [Outlook's and Explorer's preview pane](#outlooks-and-explorers-preview-pane). |
| `[explorer_pane]`, `[outlook_pane]` | `pdf`, `pptx`, `tiff`, `image` (`"fill"` or `"fit"`) and `thumbnails`, as under `[view]`, for previews in File Explorer's pane and in classic Outlook. The Fill / Fit button and T there change these; `[view]` is for the preview Space opens. |
| `[security]` | `sandbox`: the preview lock-down. `container`: also run previews in an AppContainer, so a preview can read only the file it shows and can't use the network (on by default; needs `sandbox`). `trusted_servers`: computers pictures in a Markdown or SVG file may load from without asking, like `["fs01", "files.corp.local", "*.corp.local"]`: exact names, `*.corp.local` for a whole domain, and a short name also covers its full name in this computer's own domain; a WebDAV address with a port needs its own entry. See [Security and privacy](security-and-privacy.md). |
| `[updates]` | `check`: the update check when the settings window opens. `channel`: which builds it offers: `"stable"` (releases, the default), `"beta"` (beta builds too) or `"test"` (test builds too). See [Beta and test builds](security-and-privacy.md#beta-and-test-builds). |
| `[window]` | Where the preview was last left. Delete these lines to have it open beside Explorer again. |

On a shared host an administrator can set any of these for everyone, or lock whole sections; see
[Installing on a shared host](shared-host.md#4-settings-for-everyone). Those controls show greyed out
in the settings window.

## Preview key

Space by default. In the settings window, click the key box and press the key you want, such as
Ctrl+Space or F3. In the file it is written as modifiers and one key joined by `+`:

```toml
[keys]
preview = "ctrl+space"
```

Keys the preview already uses (Esc, the arrows, paging, P, F, F5, Enter, Ctrl+A, Ctrl+C) can't be
chosen.

If QuickLook is running too, both open a preview on Space, and qlite tells you once. Giving qlite
another key lets you keep both.

## Theme

Follow system, Light or Dark, from the tray menu or `theme` under `[view]` (`"system"`, `"light"`,
`"dark"`). Follow system switches open previews as soon as Windows does.

In dark mode, text, code, CSV, Markdown, calendar, contact, font, program and certificate cards,
folders, plain spreadsheets and email headers go dark. PDF, Word and PowerPoint pages, pictures,
styled spreadsheets and email bodies keep their own colours.

## Fill and fit

Each kind of preview opens either filling the window's width or fitting a whole page or picture in
view. The Fill / Fit button in the preview's title bar, or the F key, switches it and remembers
your choice for that kind of file.

## Wheel turns pages

For PDFs, PowerPoint and OpenDocument slides and multi-page TIFFs, you can make each mouse wheel
notch go to the next or previous page, the way Page Down does in Fit. Tick **Wheel turns pages**
for that kind of file on the General tab, or set it under `[wheel_turns_pages]` (`pdf`, `pptx`,
`tiff`). It's off for all of them unless you turn it on. A page taller than the window (in Fill, or
zoomed in) scrolls a window at a time to its end before the next page, so nothing is skipped.

## Title bar buttons

Beside minimize, maximize and close, a preview's title bar has Pin (keep it open while you look at
other files, or P), Fill / Fit, and Open, which opens the file in its default app and closes the
preview. Open isn't offered for programs and scripts. Paged files show the page you're on, as
"3 / 12", before the file's name.

A shield showing whether the preview runs in the AppContainer sandbox can be added there too:
tick **Show a shield in each Preview's title bar** on the Advanced tab, or set `shield = true`
under `[security]`. It's off by default; on a shared host an administrator can turn it on for
everyone.

## Outlook's and Explorer's preview pane

Being tried out, and off by default. qlite can show its previews inside classic Outlook's reading
pane (attachments, not the email itself) and File Explorer's preview pane (Alt+P), in the same
sandbox as its other previews. On the File managers tab, set **In Outlook's and Explorer's pane
(test)** to Markdown files only, to try it, or to every type qlite reads.

- It takes the place of the previewers used now for those types, for you only, in both programs.
  **Off** puts them back. Set it to Off before you delete qlite's folder.
- qlite has to be running; otherwise the pane says so.
- Classic Outlook needs one step by an administrator first, once per computer: install qlite in
  Program Files, right-click `qlite.exe`, choose **Run as administrator** and tick **Let classic
  Outlook use qlite's previews**. Until then, on a computer with classic Outlook, this setting has
  no effect in either program and the previews used now stay. Restart Outlook after turning it on.
- Outlook may first ask you to confirm each kind of file, with a page about trustworthy sources.
  That page is Outlook's.
- Fill / Fit and the page thumbnails are remembered separately for File Explorer's pane, for
  Outlook and for Space.
- Double-clicking a file and Space work as before.
- Files marked as downloaded show on Windows 11 24H2 and later. Elsewhere File Explorer may still
  show its own warning in their place, so there qlite leaves JPEG, PNG, GIF, BMP, TIFF and icon
  files to Windows, which shows them without it. qlite never removes the mark.
- Tested so far in File Explorer on Windows 11 and, for zip and PDF files, in classic Outlook
  (Microsoft 365) on Windows Server 2022. The new Outlook can't use it.

## Portable

To keep qlite on a USB stick or in a folder of its own, put an empty `settings.toml` next to
`qlite.exe`. qlite then reads and writes that file and leaves `%APPDATA%` alone.

Previews still keep a small working folder in `%USERPROFILE%\AppData\LocalLow\qlite`, logs go
to `%LOCALAPPDATA%\qlite`, and nothing goes in the registry unless you tick **Start with
Windows** or turn on the preview pane.
