#!/usr/bin/env bash
# Every check a change must pass: the tests, and clippy on the Windows code (which also checks
# that it compiles). The commit hook and the public build both run this file, so passing here is
# passing there. What each check is for: docs/guardrails.md.
#
#   tools/check.sh
set -euo pipefail
cd "$(git rev-parse --show-toplevel)"

target=x86_64-pc-windows-gnu
if [ "$(uname -s)" = Linux ]; then
  # Checking for Windows from Linux: the target's std is small, and windres only matters for a
  # build.
  rustup target list --installed | grep -qx "$target" || rustup target add "$target" >&2
  export WINDRES="${WINDRES:-/bin/true}"
fi

# Side by side: they share no build folder lock, since the Windows one has its own.
echo "check: clippy for Windows, and the tests" >&2
lint="$(mktemp)"
trap 'rm -f "$lint"' EXIT
CARGO_TARGET_DIR="${CARGO_TARGET_DIR:-target}/check" \
  cargo clippy -q --locked --features own-decoders --target "$target" > "$lint" 2>&1 &
clippy=$!

failed=0
cargo test -q --locked --no-fail-fast || failed=1
if ! wait "$clippy"; then failed=1; fi
cat "$lint" >&2

# The scripts for Windows, read but not run (GitHub's computers have PowerShell).
if command -v pwsh > /dev/null; then
  git ls-files '*.ps1' | pwsh -NoProfile -NonInteractive -Command '
    $bad = 0
    foreach ($f in $input) {
      $errors = $null
      [void][Management.Automation.Language.Parser]::ParseFile((Resolve-Path $f), [ref]$null, [ref]$errors)
      foreach ($e in $errors) { "{0}:{1}: {2}" -f $f, $e.Extent.StartLineNumber, $e.Message; $bad = 1 }
    }
    exit $bad' >&2 || failed=1
fi

# Only where the public copy is made from: what must stay out of it.
if [ -x tools/publish-public.sh ]; then
  tools/publish-public.sh --check || failed=1
fi
exit "$failed"
