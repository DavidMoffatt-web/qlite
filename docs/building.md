# Building from source

You can build the same zip that the releases ship, either on GitHub or on your own machine.

## On GitHub, with nothing to install

1. Fork this repo.
2. In your fork, open the Actions tab and enable workflows.
3. Pick **Build**, then **Run workflow**.
4. When the run finishes (a few minutes), download the zip from the run's Artifacts.

The workflow is [.github/workflows/build.yml](../.github/workflows/build.yml). It also runs on every
push to main and every pull request here, and builds the zips attached to releases. Pushes to
the `test` and `beta` branches publish pre-releases (`vX.Y.Z-test.N`, `vX.Y.Z-beta.N`) that the
About tab's Beta and Test channels offer; new work lands on `test`, moves to `beta`, then to `main`.

## On Linux or WSL (Ubuntu or Debian)

    sudo apt install gcc-mingw-w64-x86-64 binutils-mingw-w64-x86-64 curl
    curl --proto '=https' -sSf https://sh.rustup.rs | sh -s -- -y
    . "$HOME/.cargo/env"
    rustup target add x86_64-pc-windows-gnu
    git clone https://github.com/DavidMoffatt-web/qlite && cd qlite
    cargo build --release --locked --target x86_64-pc-windows-gnu

That leaves out the AV1 and VP9 decoders the releases have for a Windows without its own. To
build them in as well:

    sudo apt install git meson ninja-build nasm make perl
    tools/video-decoders/build.sh
    cargo build --release --locked --features own-decoders --target x86_64-pc-windows-gnu

The exe is `target/x86_64-pc-windows-gnu/release/qlite.exe`. Put `pdfium.dll` next to it: take
`bin/pdfium.dll` from `pdfium-win-x64.tgz` of the
[bblanchon/pdfium-binaries](https://github.com/bblanchon/pdfium-binaries) release named in
`third_party/pdfium/VERSION` (`BUILD=8218` means release `chromium/8218`).
`third_party/pdfium/SHA256SUMS` has the hashes to check it against.

## As an MSIX package

The workflow's msix job packs the same exe and `pdfium.dll` as an `.msix`, the package the
Microsoft Store copy is made from. To make one on Windows from a built exe:

    .\tools\make-msix.ps1 -Exe <qlite.exe> -Pdfium <pdfium.dll>

Windows installs it only once it is signed (the Store signs its own copy). To try the packaged
app without a certificate, turn on Developer Mode and register the files in place; the script's
header has the steps.

### Sending it to the Store from the workflow

On a version tag the workflow's store job can submit the msix to the Store itself, using the
Microsoft Store CLI (`msstore publish`). It is off until it is set up once in the repository that
owns the Store listing:

1. Partner Center needs a Microsoft Entra tenant. If Account settings, Organization profile,
   Tenants lists none (usual for a personal Microsoft account), create a new one there; it is
   free and gives you an admin sign-in for it.
2. In [Microsoft Entra admin center](https://entra.microsoft.com), signed in to that tenant:
   App registrations, New registration, any name (for example "qlite store upload"), single
   tenant, no redirect URI. Note its Application (client) ID and Directory (tenant) ID. Under
   Certificates & secrets add a client secret and copy its Value (it is shown once; the longest
   expiry is 24 months).
3. In [Partner Center](https://partner.microsoft.com/dashboard), Account settings, User
   management, Microsoft Entra applications: add that app with the Manager role. The Seller ID is
   under Account settings, Legal info, Developer tab.
4. In the GitHub repository, Settings, Environments, New environment `microsoft-store`. Under
   Deployment branches and tags choose Selected branches and tags and add the tag rule `v*`. Add
   the environment secrets `PARTNER_CENTER_TENANT_ID`, `PARTNER_CENTER_SELLER_ID`,
   `PARTNER_CENTER_CLIENT_ID` and `PARTNER_CENTER_CLIENT_SECRET`.
5. Under Settings, Secrets and variables, Actions, Variables, add `STORE_SUBMIT`: `submit` sends
   each new version straight to certification, `draft` uploads it and leaves the submission for
   you to check and submit in Partner Center. A fork with its own listing also sets
   `STORE_APP_ID` to its Store ID.

The submission keeps the listing text of the last one, so a "What's new" note has to be edited in
Partner Center (use `draft` if you want one for every version). Each submission still goes through
Microsoft's certification before it reaches users. When the client secret expires, add a new one
and replace `PARTNER_CENTER_CLIENT_SECRET`.

## Measuring it yourself

    cd dist
    .\bench.ps1 -Files C:\some\file.pdf,C:\some\file.xlsx -Runs 5

This gives the median time to first paint and the peak memory for each file. Use real files,
ideally from the network share your users open them from.

The full comparison against QuickLook and PowerToys Peek uses `dist/compare-quicklook.ps1`; see
[BENCHMARKS.md](../BENCHMARKS.md#how-it-was-measured).
