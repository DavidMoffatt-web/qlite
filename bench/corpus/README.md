# Benchmark corpus

Every README/BENCHMARKS run uses the whole corpus: every file listed in `manifest.csv`, nothing else.

- The files live on the bench PC in `bench\corpus\<Set>\` of the bench folder. That folder is
  never cleaned, and files are never removed or replaced.
- New files are only added: put the file in a new or existing set folder, append a row to
  `manifest.csv` (with its SHA-256, source and date), and commit both in the same change.
- Before a run, the bench checks the folder against `manifest.csv` (count, names, SHA-256) and
  refuses to start on any difference. Each result folder records the manifest's commit.
- Sets: A = main set (2026-12-06), B = newer formats (2026-12-06), C = newest types (2026-12-09).

- `bench-interleaved.ps1` is the runner: two qlite builds, Space in Explorer, interleaved per file, results written after every file. It does the manifest check above and stops if it fails. Interrupted runs can be resumed: it skips files already in files.csv.
- The PC copy of the folder was built on 2026-12-15 by copying round7\bench-sets (A + Adl, B + Bdl, C). The originals were left in place. SHA-256 values come from those copies.
