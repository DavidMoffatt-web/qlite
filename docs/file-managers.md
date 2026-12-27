# Using qlite with other file managers

qlite works in Explorer, on the desktop and in Open/Save dialogs with nothing to set up. This page
covers the other file managers it can work with, and how to set each one up.

All of this is **experimental**. Everything, File Pilot, One Commander, Directory Opus and the QuickLook apps each stay off until you
turn them on in the settings file. Turning one on also turns on debug mode, so there's a log at
`%LOCALAPPDATA%\qlite\qlite-debug.log` if something misbehaves. The log lists the names of the
files you previewed, so check it before you share it. If something goes wrong, please
[open an issue](https://github.com/davidmoffatt-web/qlite/issues) and say which file manager and
version you use.

## Changing the settings

Choose Settings in the tray menu and open the File managers tab, tick the ones you use and press
OK. Or edit the settings file by hand (`%APPDATA%\qlite\settings.toml`, or the `settings.toml`
next to `qlite.exe` if you run it portable), where the file managers live under `[apps]`:

```toml
[apps]
everything = false
filepilot = false
onecommander = false
directoryopus = false
quicklook_apps = false
space_to_app = false
```

The settings window applies a change at once. After editing the file by hand, choose **Exit** in
the tray menu and start qlite again.

| File manager | Setting | Space | Arrow keys and clicks follow | Uses the clipboard |
| --- | --- | --- | --- | --- |
| Explorer, desktop, Open/Save dialogs | none | yes | yes | no |
| Everything 1.5 (voidtools) | `everything = true` | yes | yes | no |
| Everything 1.4 (voidtools) | `everything = true` | yes | no | briefly |
| File Pilot | `filepilot = true` | yes | no | briefly |
| One Commander | `onecommander = true` | yes | no | briefly |
| Directory Opus | `directoryopus = true` | yes | yes | no |
| RustyFiles, Arke | `quicklook_apps = true`, plus a setting in the app | yes | yes | no |
| Others with custom commands | a button or key you add | your key | no | no |

## Everything (voidtools)

1. Tick Everything under Settings > File managers (or set `everything = true` under `[apps]` and restart
   qlite).
2. In Everything's results, press Space to preview the selected file. Space in the search box
   types a space as usual.

In Everything 1.5, qlite reads the selected result straight from Everything's window, so nothing
touches your clipboard, and the arrow keys and clicks move the preview along, as in Explorer.

Everything 1.4 doesn't tell other programs which result is selected. There qlite asks Everything
to copy the selected path (its **Copy Full Name to Clipboard** command), reads it, and puts your
clipboard back, as QuickLook does. That happens on Space only, so the arrow keys and clicks don't
move the preview in 1.4.

**Run Everything normally, not as administrator.** Windows keeps programs that aren't elevated,
qlite included, from reading or sending keys to an elevated window, so Space does nothing there.
qlite shows a tray notice once when it sees Everything running as administrator. Everything only
needs admin rights to index your drives, and its Everything Service does that for it: tick
**Everything Service** under Tools > Options > General (or choose it when installing), then
untick **Run as administrator** if it's on, and start Everything again. The same goes for File
Pilot, One Commander and Directory Opus: run them normally.

## File Pilot

1. Tick File Pilot under Settings > File managers (or set `filepilot = true` under `[apps]` and restart
   qlite).
2. In File Pilot's file list, press Space to open or close a preview.

File Pilot can't tell other programs which file is selected. So when you press Space, qlite
presses File Pilot's copy-path keys (Ctrl+Shift+C) for you, reads the path, and puts your
clipboard back as it was. Things to know:

- Keep Ctrl+Shift+C set to copy path in File Pilot, or qlite can't find the file.
- The path can still show up in clipboard history (Win+V) on some setups.
- The preview doesn't follow the arrow keys. Press Space again on the next file.
- File Pilot's own Space action (its side panel) is held back while qlite uses Space. See
  [Space in File Pilot, One Commander and Directory Opus](#space-in-file-pilot-one-commander-and-directory-opus).

## One Commander

1. Tick One Commander under Settings > File managers (or set `onecommander = true` under `[apps]` and restart
   qlite).
2. In One Commander's file list, press Space to open or close a preview.

This works the same way as File Pilot: One Commander's copy-path keys are also Ctrl+Shift+C, and
the same notes apply. One Commander's own Space preview is held back while qlite uses Space.

## Directory Opus

1. Tick Directory Opus under Settings > File managers (or set `directoryopus = true` under `[apps]`
   and restart qlite).
2. In Opus's file list, select a file and press Space to open or close a preview.

qlite asks Opus which file is selected, the way QuickLook does, so nothing touches
your clipboard. The arrow keys and clicks move the preview along. Space in a rename, path or
search box types a space as usual.

Opus normally uses Space to select files. That is held back while qlite uses Space; see
[Space in File Pilot, One Commander and Directory Opus](#space-in-file-pilot-one-commander-and-directory-opus).

## RustyFiles and Arke (apps that send files to QuickLook)

RustyFiles and Arke can hand the selected file to QuickLook themselves, over QuickLook's pipe.
With this switch on, qlite listens on that pipe in QuickLook's place, so they reach qlite
instead. The app reads its own selection, so qlite never touches the keyboard or the clipboard
there, and the preview follows the arrow keys and clicks.

1. Quit QuickLook if it runs (only one program can own the pipe), and keep it from starting
   with Windows.
2. Tick "RustyFiles, Arke" under Settings > File managers (or set `quicklook_apps = true` under
   `[apps]` and restart qlite).
3. Set up the app as below. Then press Space on a file to open the preview, and Space again to
   close it.

**RustyFiles:** turn on Settings > DirectLook > **Space opens QuickLook**. You can turn
DirectLook itself off on the same page.

**Arke:** open Settings > Integration > Programs and fill in two boxes. Replace the path with
where your `qlite.exe` is.

- **Preview program for Space:**
  ```
  pipe:\\.\pipe\QuickLook.App.Pipe.{sid} QuickLook.App.PipeMessages.Toggle|{file} || "C:\Tools\qlite\qlite.exe" --toggle {file}
  ```
- **Message on selection change:**
  ```
  QuickLook.App.PipeMessages.Switch|{file}
  ```

The part after `||` is used when qlite isn't listening on the pipe (the switch is off, or qlite
isn't running): Arke then starts `qlite.exe --toggle` itself, which works too but doesn't follow
the arrow keys. If you only want that, `"C:\Tools\qlite\qlite.exe" --toggle {file}` on its own
works as the preview program, with no switch in qlite.

## Space in File Pilot, One Commander and Directory Opus

By default, when qlite opens or closes a preview in File Pilot, One Commander or Directory
Opus, the app doesn't see that Space. Otherwise File Pilot's side panel or One Commander's own
preview would open as well, and Opus would change the selection. You have two ways to change that:

- **Let Space through as well:** set `space_to_app = true` under `[apps]`. qlite still opens its
  preview, and the app's own Space action runs too.
- **Give qlite its own key:** set `preview` under `[keys]`, for example `preview = "ctrl+q"` or
  `"f3"`. Space is then left to the app, and the key you chose opens and closes
  qlite's preview everywhere, including Explorer. Keys the preview already uses (P, F, F5,
  Ctrl+A, Ctrl+C, and Enter, which plays and pauses audio and video) can't be chosen.

## Other file managers (Total Commander, SpeedCommander, XYplorer and others)

Many file managers can run a program on the selected file from a toolbar button or a key. Point
that command at qlite:

```
qlite.exe --toggle "<the selected file>"
```

Write the full path to `qlite.exe`, and use your file manager's placeholder for the selected
file in place of `<the selected file>` (check its help for the exact name). Then bind the command
to a key. The same key opens the preview and, pressed again on the same file, closes it. Pressed
on another file, it moves the preview to that file.

While qlite is running in the tray, the preview is opened by it, as with Space. When it isn't,
the preview still opens, and keeps a debug log.

Two more commands help an app that wants the preview to follow its selection, when it can't use
QuickLook's pipe (for example because QuickLook is running and holds it):

```
qlite.exe --switch "<file>"
qlite.exe --close
```

`--switch` moves an open preview to another file, and `--close` closes it. Neither opens a
preview, so an app can run `--switch` every time its selection changes. Pinned previews are left
alone.

A launcher can also show the preview inside a frame of its own, with no title bar and in its
own colours, by adding `--host "<spec>"` to `--toggle` or `--switch`. The spec's keys (frame,
corners, theme, colours, and `ready` and `closed` events) are described at the top of
`src/host_frame.rs`. Without `--host`, nothing changes.
