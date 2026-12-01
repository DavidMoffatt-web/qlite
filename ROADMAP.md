# qlite roadmap

Goal: a native Rust previewer for shared Citrix/RDS hosts: minimal RAM, fast open/close.

## Prototype (done)
PDF (pdfium, mmap) and spreadsheets (calamine) in a plain Win32 window; `--bench` mode.
Measured on one machine: ~82-141 ms to first pixel, 18-24 MB peak working set, 6-8 MB private
(QuickLook + prevhost on the same files: ~200-230 MB peak working set, 143-181 MB private).

## M1 - daily-usable shell  (step 1 written: qlited.exe hook + shell selection, untested)
- Resident hotkey process (a few MB): Space on a file in Explorer/desktop spawns a viewer, Space/Esc closes.
- Detect the selected file (Explorer, desktop, file dialogs).
- Single-instance handling, tray icon, XML/TOML settings, DPI awareness.
- Viewer polish: PDF zoom + page nav, spreadsheet sheet tabs + date/number formatting, images, plain text.

## M2 - Office
- Host the Windows Office preview handler (IPreviewHandler via COM) for .docx/.xlsx/.pptx.
- Measure prevhost cost vs. an own fast renderer; decide hybrid strategy.

## M3 - hardening
- Citrix/Server testing, network-share performance, large-file limits, crash handling, installer/zip.
