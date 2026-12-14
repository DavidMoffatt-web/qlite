# qlite privacy policy

qlite collects no personal data. It has no telemetry, no crash reports, no ads and no accounts,
and it never sends your files, file names or anything about you anywhere.

## The network

Previews and the tray never use the network.

The copy from GitHub asks github.com for the newest release number when its settings window
opens. That is one plain request that sends nothing about you or your files (GitHub sees what
any web request shows, such as your IP address, under
[GitHub's own privacy statement](https://docs.github.com/site-policy/privacy-policies/github-general-privacy-statement)).
If you choose to get beta or test builds, the request reads GitHub's releases feed instead.
If you press **Update now**, it downloads the release from github.com. You can switch the check
off on the settings window's About tab, or an administrator can switch it off for everyone.

The copy from the Microsoft Store never uses the network. The Store updates it.

## What qlite keeps on your computer

Everything qlite stores stays on your computer:

- its settings file (`%APPDATA%\qlite\settings.toml`), with your choices and the last window
  position;
- logs in `%LOCALAPPDATA%\qlite`: an error log if qlite crashes, and a debug log only if you
  turn debug mode on. These hold error messages, file names and timings, never file contents;
- copies of email attachments you preview, in `%USERPROFILE%\AppData\LocalLow\qlite\tmp`,
  removed when the preview closes. Previews write only in that folder (LocalLow is the one
  Windows sets aside for sandboxed programs), so they can't change qlite's logs;
- a startup entry in the registry, only if you turn on **Start with Windows**.

When qlite is installed from the Microsoft Store, Windows keeps these files in qlite's package
folder instead, and removes them when you uninstall it.

## Keys and clicks

To preview the file you selected, qlite watches for the Space key through a keyboard hook, and
for clicks through a mouse hook while a preview is open (so the preview follows your selection).
It acts on those keys and clicks only, and records or stores no keystrokes.

## Questions

Open an issue at https://github.com/DavidMoffatt-web/qlite/issues.

More detail on how qlite handles files it previews is in
[Security and privacy](docs/security-and-privacy.md).
