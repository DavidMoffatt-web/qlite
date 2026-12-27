# Translating qlite

qlite's own text can be shown in other languages. Each language is one text file in
[`lang/`](../lang), and you don't need to know how to program to add or correct one.

## Correct a translation

1. Open the language's file on GitHub, such as [`lang/zh-CN.toml`](../lang/zh-CN.toml), and press
   the pencil (**Edit this file**). GitHub makes your own copy of the project if you need one.
2. Change the text on the right of the `=`.
3. Press **Commit changes**, then open a pull request against the **`test`** branch.

## Add a language

1. Copy [`lang/template.toml`](../lang/template.toml) to `lang/<code>.toml`, where the code is
   Windows' name for the language: `de.toml`, `fr.toml`, `pt-BR.toml`, `zh-TW.toml`.
2. Fill in `name` with the language's own name for itself, such as `"Deutsch"`.
3. Fill in the translations between the empty quotes, as many as you like. Anything left empty
   shows in English.
4. Open a pull request against the **`test`** branch.

## Writing the lines

```toml
"This file was moved or deleted" = "Diese Datei wurde verschoben oder gelöscht"
"Downloading qlite {version}..." = "qlite {version} wird heruntergeladen..."
```

- Leave the English on the left as it is: qlite finds the translation by it.
- Keep every `{part}` in braces, spelled the same. qlite fills those in, and they can go
  wherever your language needs them.
- `\n` is a line break, and `\"` is a quote inside the text.
- The settings window has a fixed size, so keep its labels and buttons about as long as the
  English.
- The lines under "Pictures on another computer" and "The shield's hint" are safety warnings.
  Keep their full meaning.
- Lines starting with `#` are notes. You can add your name in one at the top.

The build checks each pull request, and names the line if something is wrong with the file.

## Drafts

A file with `draft = true` hasn't been checked by someone who speaks the language. It is listed in
Settings as a draft, and is only used when someone picks it there. Once it has been checked, the
line becomes `draft = false`, and qlite then uses the language by itself when Windows is in it.

## Not translated yet

Many messages about particular kinds of file, dates, the settings file's comments, the debug log,
the command line and the administrator's windows are still in English only.
