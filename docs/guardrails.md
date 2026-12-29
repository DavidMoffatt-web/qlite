# Guardrails

`tools/check.sh` runs every check a change must pass, in one to two minutes on four cores. The commit
hook runs it, and so does the build workflow before anything is published. Turn the hook on with
`git config core.hooksPath tools/hooks`.

Each check is here because qlite broke that way at least once.

## Found while compiling

| Guard | The breakage |
|---|---|
| `distinct!` (`src/distinct.rs`) | Two timers, buttons or messages with the same number: one did the other's work. A repeat doesn't compile. |
| `UiCell` (`src/ui_cell.rs`) | A message arrived while a window's state was in use, and the second borrow ended the Viewer. `UiCell` lends its value only for a closure. |
| `threads::spawn` (`src/threads.rs`) | Windows can refuse a thread; the standard `spawn` then panics. |
| `string_slice` lint, `Cut` (`src/cut.rs`) | Text cut inside a character. Use `Cut`, which gives nothing instead of crashing. |
| `cast_ptr_alignment` lint | A pointer cast to a type its bytes weren't lined up for. |
| `clippy.toml` | Calls that open a file by name, load a DLL by name, make memory executable, or wait on another window while messages still come in. Each entry says what to use instead. |

Where a call really is right, write `#[expect(the lint, reason = "...")]`. A test refuses one
without a reason.

## `tests/hostile_files.rs`: damaged files

Takes one small sample of every format and damages it thousands of ways: every number at its
extremes, every tag nested or repeated, every value swapped, then random damage. Each result is
opened, painted, selected and copied. A crash, a hang, a deep stack or too much memory fails, and
the message names the sample and the number of the damage.

- `HOSTILE='deck.pptx (ppt/presentation.xml) #287' cargo test --test hostile_files` runs that one again.
- `HOSTILE_ONLY=pptx,odp` runs some samples; `HOSTILE_ROUNDS=20` tries more random damage. Do both
  after changing a reader.

It uses processor time, so a busy computer doesn't fail it.

## `tests/every_format.rs`: what every preview must do

Every sample must stop repainting, copy the same text at any size, keep text inside the window,
wrap long lines (Chinese too), copy what a drag covers, keep its tab and place on reload, follow
a new theme and new settings, obey its switch in Settings, work the same inside an archive, and
open no file but its own.

## `tests/guardrails.rs`: rules about the source

Files opened by name outside `file_access`, state in a plain `RefCell` in the window code,
switched-off lints and tests, dead links in the docs, and build jobs without a time limit.

## The build

`tools/exe-imports.txt` lists the DLLs the exe needs to start. The build stops if that list grows,
because a DLL some computers lack means qlite doesn't start there.

## Adding a format

Add a small, valid file to `tests/support/samples.rs` that uses what the format can do: pages that
lead to pages, a table, a picture, a link. Both format tests pick it up by themselves, and
`every_format` fails until each format has one. Damage only finds a bug in a part of the reader
that the sample reaches, so a plain sample finds little.

## What this doesn't cover

Nothing here runs qlite on Windows. Title bar buttons, Explorer, the preview key, video playback,
Citrix and the sandbox still need trying by hand. PDFs
have no sample either, since their reader is a Windows DLL.
