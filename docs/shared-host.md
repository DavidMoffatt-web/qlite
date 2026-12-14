# Installing on a shared host

On a shared host (Citrix, RDS) you can install one copy of qlite that users can run but not change,
set some settings for everyone, and update it yourself without signing anyone out. Each user still
gets their own small background process in their own session, with their own settings in
`%APPDATA%\qlite\settings.toml`.

qlite doesn't need a GPU: audio and video play with the decoders Windows already has, on the CPU.

Every step below can be done in File Explorer. Commands are given as an alternative where they help.

## 1. Download

From [Releases](https://github.com/DavidMoffatt-web/qlite/releases/latest), download
`qlite-<version>-win-x64.zip` and `SHA256SUMS.txt`. Right-click the zip, choose **Properties**,
tick **Unblock** and press OK.

To check the download, compare the zip's SHA-256 with its line in `SHA256SUMS.txt`, for example with
`certutil -hashfile qlite-<version>-win-x64.zip SHA256`.

## 2. Copy it to Program Files

The zip holds one folder with four files: `qlite.exe`, `pdfium.dll`, `LICENSE.txt` and
`THIRD-PARTY-NOTICES.txt`. Create `C:\Program Files\qlite` and copy the four files (not the folder)
into it. Explorer asks for administrator approval.

Users can read and run files in Program Files by default, but not change them. A read-only network
share works too.

To make qlite easy to find, you can also put a shortcut to `C:\Program Files\qlite\qlite.exe` in
`C:\ProgramData\Microsoft\Windows\Start Menu\Programs`, which adds it to every user's Start menu.

## 3. Start it for each user

**Per user (recommended).** Each user starts qlite once (from the Start menu shortcut, or by opening
`qlite.exe`), then chooses **Start with Windows** in its tray menu. That adds a startup entry for
that user only, and each user can turn it off again from the same menu.

**For everyone at once.** Alternatively, add a value to the machine's Run key, from an administrator
command prompt:

    reg add HKLM\Software\Microsoft\Windows\CurrentVersion\Run /v qlite /d "\"C:\Program Files\qlite\qlite.exe\"" /f

qlite then starts for every user at their next sign-in. The tray's **Start with Windows** item only
shows a user's own entry, so it stays unticked in this setup. Use one way or the other, not both.

On a copy users can't write to, **Update now** in the settings window can't update qlite, so you'll
usually want the update check off for everyone (next step). You update it yourself (step 5).

## 4. Settings for everyone

If `C:\ProgramData\qlite\settings.toml` exists, qlite reads it in the background process, in every
preview and in the settings window. It has the same format as a user's file. Any key it sets
overrides the user's value, and in the settings window those controls are greyed out with "Some
settings are set by your administrator." Keys it doesn't set stay each user's choice. qlite never
writes this file and never copies its values into a user's file.

An example that suits a shared host:

```toml
[updates]
check = false        # you update with --admin-update; qlite makes no network requests at all

[security]
sandbox = true       # users can't turn the preview lock-down off

[apps]
everything = false   # experimental file manager support stays off
filepilot = false
onecommander = false
quicklook_apps = false

[media]
autoplay = false     # video decodes on the shared CPU, so it waits for a click
```

With `check = false`, the About tab says "Updates are managed by your administrator."

Updates come from stable releases. To have the shared copy take beta or test builds (on a test
host, say), set `channel = "beta"` or `"test"` under `[updates]`: **Update from GitHub** and
`--admin-update` then install the newest build of that channel.

### Locking whole sections

To take a whole section out of users' hands, list it under `[admin]`:

```toml
[admin]
lock = ["types", "apps"]   # users can't change which types preview, or the file manager switches

[types]
video = false              # still set any key you want; the rest of [types] use qlite's defaults
audio = false
```

In a locked section, a key your file sets uses your value, and every other key uses qlite's default.
Users' own files are ignored for that section, and in the settings window every control in it is
greyed out. A tab whose settings are all locked says "These settings are set by your administrator."

| Section | What it holds | Settings tab |
|---|---|---|
| `types` | Which file types Space previews | File types |
| `media` | Autoplay and volume for audio and video | File types |
| `apps` | Other file managers (Everything, FilePilot, One Commander, QuickLook apps) and Space in them | File managers |
| `keys` | The preview key | General |
| `view` | Theme, and Fill or Fit per kind of file | General |
| `sheet` | Spreadsheet and CSV row and column limits | Advanced |
| `security` | The preview sandbox | Advanced |
| `debug` | Debug logging | Advanced |
| `updates` | The update check | About |
| `program` | The SHA-256 and VirusTotal links on program previews | Advanced |

`lock` takes the names in brackets and quotes, on one line or spread over several. A name qlite doesn't know is skipped and, in debug mode, logged as `admin_lock_unknown`.
`[window]` (where each user's preview opens) can't be locked.

### It must be owned by the local Administrators group

Any user can create files in `C:\ProgramData`, so qlite only honours the file when **both** the
`qlite` folder and `settings.toml` are owned by the local **Administrators** group (or SYSTEM or
TrustedInstaller), and neither is a link. A folder you create in Explorer is owned by your own
account, even if that account is an administrator, and qlite then ignores the file. A domain
"Administrator" user account doesn't count either; it has to be the local group.

To set it up in Explorer:

1. Open `C:\ProgramData` (type it in the address bar; the folder is hidden). Create a folder named
   `qlite`.
2. Put your `settings.toml` in it. To write one in Notepad, save it as type "All files" so it
   doesn't become `settings.toml.txt`.
3. Right-click the `qlite` folder > **Properties** > **Security** > **Advanced**.
4. Next to **Owner**, click **Change**. Under **From this location**, click **Locations** and pick
   this computer (not the domain). Type `Administrators`, click **Check Names**, then OK.
5. Tick **Replace owner on subcontainers and objects**, then OK and OK.
6. Right-click `settings.toml` > **Properties** > **Security**, and check that **Users** has Read
   (or Read & execute) only, not Modify or Write.

Or from an administrator command prompt:

    icacls C:\ProgramData\qlite /setowner *S-1-5-32-544 /T
    icacls C:\ProgramData\qlite

### Restart qlite after changing it

Each preview and the settings window read the file when they open, but the background process reads
it only when it starts (or when the user saves in the settings window). After you create or change
the file, restart qlite: tray > **Exit**, then start it again, or have users sign out and back in.

A line qlite can't read is skipped and the rest still apply. The `[window]` section is ignored.

### If previews don't open

Some remote-desktop software loads its own DLLs into every program, and the preview sandbox refuses
add-in DLLs. If previews fail to open on your host, set `sandbox = false` under `[security]` in this
file.

## 5. Updating

### From the settings window

Sign in to the host as an administrator and open qlite's settings (tray > **Settings**). On a copy
users can't change, the **About** tab shows **Update for everyone...** with the UAC shield. Press it
and approve the prompt, and the "Update qlite for everyone" window opens:

- **Update from GitHub** downloads the newest release and its `SHA256SUMS.txt`, checks them, and
  installs it. It only installs a release newer than this one. It asks GitHub even when
  `[updates] check = false`, because you pressed the button; users still make no network requests.
- **Install from zip...** installs a zip you pick, with its `SHA256SUMS.txt` beside it (for hosts
  without internet, or to go back to a particular release).
- **Roll back** swaps the previous version back in. It shows only when there is one.

Above the steps, the window says which users are running qlite and, after an update or rollback,
how many have moved over and who is still waiting for their previews to close. Each step is listed in the window, and each run adds a line to the update log, exactly as
`--admin-update` does (it is the same update). Your own open previews close first. You can also
right-click `qlite.exe` and choose **Run as administrator**: on a shared copy that opens the same
window instead of starting qlite.

Users who aren't administrators see no button, just "Updates are managed by your administrator"
when update checks are off.

### From the command line

Download the new release zip and its `SHA256SUMS.txt` into the same folder (local or a share), then
run from an administrator command prompt:

    start /wait "" "C:\Program Files\qlite\qlite.exe" --admin-update \\server\share\qlite-<version>-win-x64.zip
    echo %errorlevel%

qlite refuses the zip unless `SHA256SUMS.txt` is beside it, lists it and matches. Without a zip
path, `--admin-update` downloads the newest release from GitHub and checks it the same way. It
installs into the folder `qlite.exe` is in, prints each step, and doesn't ask for elevation: if it
can't write to the folder it says so and exits with 2. (`qlite.exe` has no console of its own, so
`start /wait` is what lets you see the output and the exit code. In PowerShell,
`(Start-Process -Wait -NoNewWindow -PassThru "C:\Program Files\qlite\qlite.exe" -ArgumentList '--admin-update').ExitCode`
does the same.)

**Nobody has to sign out.** Each running qlite watches its folder. When `qlite.exe` changes, it waits
for 2 seconds of quiet and for that user's previews to close, starts the new version and exits.
Previews that were open keep running from the old files until they close; if one is still open
when you update again, the update stops with "in use", and you try again in a minute. On a network
share that doesn't deliver change notifications, users move over the next time qlite starts.

The previous version stays as `qlite.exe.old` and `pdfium.dll.old`. Only one previous version is
kept; the next update replaces it.

## Rolling back

    start /wait "" "C:\Program Files\qlite\qlite.exe" --admin-update --rollback

swaps `qlite.exe.old` and `pdfium.dll.old` back in. The version you rolled back from becomes the
`.old` one, so running it again returns to it. It refuses if there is no previous version. Running
copies follow it the same way.

## Exit codes

| Code | Meaning |
|---:|---|
| 0 | Done (or already up to date) |
| 1 | Arguments that don't go together (a zip and `--rollback`) |
| 2 | The folder isn't writable: run it as administrator |
| 3 | The zip or its `SHA256SUMS.txt` is missing, doesn't match or isn't a release |
| 4 | The download from GitHub failed |
| 5 | The files couldn't be swapped (anything moved was put back), or this copy isn't named `qlite.exe` |
| 6 | `--rollback` with no previous version |
| 7 | GitHub's latest release is older than this copy, so nothing was installed |

## How updates treat your files

- The program files are swapped first and the text files after, so a failed update changes none of
  them.
- An existing `.old` file is overwritten only if it is a program; otherwise the update stops before
  changing anything. `LICENSE.txt` and `THIRD-PARTY-NOTICES.txt` are replaced only when they are
  qlite's own.
- While an update or rollback runs, qlite holds an empty `qlite-update.lock` in the folder, so a
  second update at the same time stops with "another update is running". It is left there
  afterwards.
- An administrator's update leaves the `.old` files for `--rollback`. qlite deletes them only after
  a user's own **Update now** on a copy of their own.
- Running qlite elevated on a shared copy opens the update window above, not a second qlite.

## Update log

Every update and rollback (from the window or `--admin-update`) adds one tab-separated line to
`C:\ProgramData\qlite\update.log` when that folder is already owned by Administrators (see above) or
the update runs elevated and creates it. Otherwise it writes `qlite-update.log` beside `qlite.exe`.
A line holds the UTC time, the user name, `update` or `rollback`, `from -> to`, the zip path or
`GitHub`, and `ok` or why not. qlite never removes lines from it.

## Uninstalling

1. Remove the startup entries: users untick **Start with Windows** in the tray, or delete the `qlite`
   value under `HKLM\Software\Microsoft\Windows\CurrentVersion\Run` if you added it.
2. Once users have signed out, delete `C:\Program Files\qlite` and `C:\ProgramData\qlite`.
