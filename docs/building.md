# Building from source

You can build the same zip that the releases ship, either on GitHub or on your own machine.

## On GitHub, with nothing to install

1. Fork this repo.
2. In your fork, open the Actions tab and enable workflows.
3. Pick **Build**, then **Run workflow**.
4. When the run finishes (a few minutes), download the zip from the run's Artifacts.

The workflow is [.github/workflows/build.yml](../.github/workflows/build.yml). It also runs on every
push to main and every pull request here, and builds the zips attached to releases.

## On Linux or WSL (Ubuntu or Debian)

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

## As an MSIX package

The workflow's msix job packs the same exe and `pdfium.dll` as an `.msix`, the package the
Microsoft Store copy is made from. To make one on Windows from a built exe:

    .\tools\make-msix.ps1 -Exe <qlite.exe> -Pdfium <pdfium.dll>

Windows installs it only once it is signed (the Store signs its own copy). To try the packaged
app without a certificate, turn on Developer Mode and register the files in place; the script's
header has the steps.

## Measuring it yourself

    cd dist
    .\bench.ps1 -Files C:\some\file.pdf,C:\some\file.xlsx -Runs 5

This gives the median time to first paint and the peak memory for each file. Use real files,
ideally from the network share your users open them from.

The full comparison against QuickLook and PowerToys Peek uses `dist/compare-quicklook.ps1`; see
[BENCHMARKS.md](../BENCHMARKS.md#how-it-was-measured).
