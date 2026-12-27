# Security and privacy

## Files you don't trust

A preview reads the file, so qlite is careful with what a file can ask of it.

- It never fetches anything from the web. A picture in a Markdown or SVG file can come from
  beside the file or from one of your drives (mapped network drives too). A picture on another
  computer (`\\server\share\...`) isn't opened: opening it makes Windows sign in to that
  computer as you, which would hand your Windows credentials to whoever wrote the file. The
  preview shows where each one points, and a strip offers **Load pictures** for that file after
  a warning. A downloaded file gets no such button. Computers listed in `trusted_servers` under
  `[security]` in the [settings file](settings.md), and the computer the file itself is on, are
  loaded without asking. A name there matches that exact name, `*.corp.local` matches a whole
  domain, and a short name (`fs01`) also matches its full name in this computer's own domain.
  A WebDAV address with a port (`\\fs01@ssl@443`) needs its own entry. Links that are symbolic links or junctions are judged by where they
  lead.
- It never deletes your files.
- Each preview may use at most 1 GB of memory (1.5 GB for the separate process that decodes HEIC
  photos). A file made to use more ends that preview, and the next Space says it couldn't be
  previewed.

## The preview sandbox

Each preview runs in a sandbox, started at low integrity by the tray process. It can read your
files but can't create, change or delete them, can't load add-in DLLs or run code from data,
can't start other programs, can't send messages or key presses to your other windows, and can't
read the clipboard. Photos are decoded in a separate process with the same limits. Windows
enforces this, so it holds even if a file manages to take over the program reading it.

A preview writes in one folder only, `AppData\LocalLow\qlite` (LocalLow is the folder Windows
keeps for sandboxed programs). Its lines in the debug log go through a handle that can only add
to the end of the log. The tray process and an administrator's update never write anywhere a
preview can, and they refuse to write through a link.

What the sandbox does not stop is reading: a preview taken over by a file could read your files
or the screen, and Windows doesn't keep a low-integrity program off the network. PDFs are read by
pdfium and pictures and video by Windows' own codecs (or, for AV1 and VP9 video where Windows has
none, by the dav1d and libvpx decoders inside qlite), so keep Windows and qlite up to date.

If previews stop working on a computer whose other software has to load into every program (some
remote-desktop add-ins do), set `sandbox = false` under `[security]` in the
[settings file](settings.md).

## The update check

When the settings window opens, qlite asks github.com for the newest release number: one plain
request that sends nothing about you or your files. That is the only time qlite uses the network.
Previews and the tray never go online.

If there is a newer release, the About tab offers **Update now**. It downloads the release zip and
its `SHA256SUMS.txt`, refuses the zip unless the checksum matches, and replaces only `qlite.exe`,
`pdfium.dll` and the two text files. It needs a folder you can write to; on a shared copy,
the About tab says your administrator updates it instead.

To switch the check off, untick **Check for updates when Settings opens** on the About tab, or set:

```toml
[updates]
check = false
```

**Check now** on the About tab still works when it is off. On a shared host the administrator can
turn it off for everyone and update the shared copy instead; see
[Installing on a shared host](shared-host.md).

### Beta and test builds

New work goes out as test builds first, then as beta builds, then in a release. Both are
pre-releases on the [releases page](https://github.com/DavidMoffatt-web/qlite/releases), named like
`0.2.1-test.7` and `0.2.1-beta.1`, built and checked the same way as releases. To get them, pick
**Beta builds too** or **Test builds too** under **Get** on the About tab, or set:

```toml
[updates]
channel = "beta"     # or "test"; "stable" is the default
```

On Beta or Test the check reads GitHub's releases feed instead (still one plain request to
github.com). A beta or test build shows **Send feedback** on the About tab, which opens a new GitHub
issue already naming the build. Going back to **Stable releases** keeps the build you have until a
release is newer; qlite never installs an older version.

## What qlite keeps on your computer

- Settings in `%APPDATA%\qlite\settings.toml`, or next to `qlite.exe` when
  [portable](settings.md#portable).
- Logs in `%LOCALAPPDATA%\qlite`, and a small working folder for previews in
  `%USERPROFILE%\AppData\LocalLow\qlite`.
- A startup entry in the registry, only if you tick **Start with Windows**.
