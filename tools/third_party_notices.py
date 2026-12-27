#!/usr/bin/env python3
"""Writes THIRD-PARTY-NOTICES.txt: the license notices for everything shipped in dist.

    python3 tools/third_party_notices.py

Run it after changing Cargo.toml/Cargo.lock or updating pdfium.dll, commit the result, and copy
THIRD-PARTY-NOTICES.txt next to qlite.exe whenever you hand the exe to anyone.

It covers:
- every crate compiled into qlite.exe for the Windows target (normal dependencies only, so
  build scripts, proc macros and dev-dependencies, which never reach the exe, are left out),
- the Rust standard library and the MinGW-w64 runtime that the GNU target links in statically,
- ECMA-376's preset shape definitions, converted into src/documents/drawing/presets.txt,
- dav1d and libvpx, the AV1 and VP9 decoders in qlite.exe, from third_party/video-decoders,
- pdfium.dll and the libraries inside it, from third_party/pdfium (the licenses/ folder of the
  bblanchon/pdfium-binaries release named in third_party/pdfium/VERSION; replace that folder
  when you update pdfium.dll).

Where a crate offers a choice of licenses we take the first of PREFERRED that it offers, so the
notice is short and GPL-3.0 compatible.
"""

import json
import os
import re
import subprocess
import sys

ROOT = os.path.dirname(os.path.dirname(os.path.abspath(__file__)))
TARGET = "x86_64-pc-windows-gnu"
OUT = os.path.join(ROOT, "THIRD-PARTY-NOTICES.txt")

PREFERRED = ["MIT-0", "CC0-1.0", "MIT", "Zlib", "ISC", "BSD-3-Clause", "BSD-2-Clause", "Apache-2.0", "Unlicense", "bzip2-1.0.6", "Unicode-3.0"]

# Which files in a crate hold a given license, by upper-cased file name.
FILE_HINTS = {
    "MIT-0": lambda n: "MIT0" in n or "MIT-0" in n,
    "CC0-1.0": lambda n: "CC0" in n,
    "MIT": lambda n: "MIT" in n and "MIT0" not in n and "MIT-0" not in n,
    "Zlib": lambda n: "ZLIB" in n,
    "ISC": lambda n: "ISC" in n,
    "Apache-2.0": lambda n: "APACHE" in n,
    "Unlicense": lambda n: "UNLICENSE" in n,
    "Unicode-3.0": lambda n: "UNICODE" in n,
}
# Crates whose license file names do not follow the usual pattern.
OVERRIDES = {
    ("encoding_rs", "BSD-3-Clause"): ["LICENSE-WHATWG"],
}
GENERIC = ("LICENSE", "LICENSE.MD", "LICENSE.TXT", "COPYING", "COPYING.TXT")

RULE = "=" * 78

ATTRIBUTION = """\
qlite (QuickLook-Lite) is licensed under GPL-3.0-or-later; see LICENSE in its source.
It includes the third-party software listed below, each under its own license.

Portions of this software are copyright (c) The FreeType Project (www.freetype.org).
All rights reserved.

This software is based in part on the work of the Independent JPEG Group.

FreeType is used under the FreeType License (FTL), not its GPLv2 option.
HEIC, HEIF and WebP images are decoded by Windows codecs that the user installs;
qlite does not include them.
"""

# The video decoders' texts in third_party/video-decoders: title and file.
DECODERS = [
    ("dav1d {DAV1D} (AV1 decoder, BSD-2-Clause)", "dav1d.txt"),
    ("dav1d: Alliance for Open Media Patent License 1.0", "dav1d-aomedia-patent-license.txt"),
    ("libvpx {LIBVPX} (VP9 decoder, BSD-3-Clause)", "libvpx.txt"),
    ("libvpx: additional patent grant", "libvpx-patents.txt"),
]


def shipped_crates():
    meta = json.loads(
        subprocess.check_output(
            ["cargo", "metadata", "--format-version", "1", "--locked", "--filter-platform", TARGET],
            cwd=ROOT,
        )
    )
    packages = {p["id"]: p for p in meta["packages"]}
    nodes = {n["id"]: n for n in meta["resolve"]["nodes"]}
    root = meta["resolve"]["root"]
    seen, stack = set(), [root]
    while stack:
        pid = stack.pop()
        if pid in seen:
            continue
        seen.add(pid)
        for dep in nodes[pid]["deps"]:
            if not any(k["kind"] is None for k in dep["dep_kinds"]):
                continue  # build or dev dependency
            pkg = packages[dep["pkg"]]
            if any("proc-macro" in t["kind"] for t in pkg["targets"]):
                continue  # runs in the compiler only
            stack.append(dep["pkg"])
    seen.discard(root)
    return sorted((packages[i] for i in seen), key=lambda p: (p["name"], p["version"]))


def choose(expr):
    """Licenses we take from an SPDX expression: one per AND term, the preferred option of each OR."""
    expr = expr.replace("/", " OR ").replace("(", " ").replace(")", " ")
    chosen = []
    for term in re.split(r"\s+AND\s+", expr.strip()):
        options = [o.strip() for o in re.split(r"\s+OR\s+", term) if o.strip()]
        ranked = [o for o in PREFERRED if o in options]
        if not ranked:
            sys.exit(f"no preferred license among {options!r}; extend PREFERRED")
        chosen.append(ranked[0])
    return chosen


def license_files(pkg, lic):
    folder = os.path.dirname(pkg["manifest_path"])
    names = sorted(os.listdir(folder))
    if (pkg["name"], lic) in OVERRIDES:
        picked = OVERRIDES[(pkg["name"], lic)]
    else:
        hint = FILE_HINTS.get(lic, lambda n: False)
        picked = [n for n in names if hint(n.upper())]
        if not picked:
            picked = [n for n in names if n.upper() in GENERIC]
    if not picked:
        sys.exit(f"{pkg['name']} {pkg['version']}: no file for {lic}; add an OVERRIDES entry")
    return [os.path.join(folder, n) for n in picked]


def read(path):
    with open(path, encoding="utf-8", errors="replace") as f:
        return f.read().replace("\r\n", "\n").strip() + "\n"


def section(title, body):
    return f"{RULE}\n{title}\n{RULE}\n\n{body}\n"


def main():
    crates = shipped_crates()
    parts = [ATTRIBUTION, "\nContents\n"]
    pdfium_dir = os.path.join(ROOT, "third_party", "pdfium")
    version = dict(
        line.split("=", 1) for line in read(os.path.join(pdfium_dir, "VERSION")).split() if "=" in line
    )
    pdfium_ver = ".".join(version[k] for k in ("MAJOR", "MINOR", "BUILD", "PATCH"))
    licenses = sorted(os.listdir(os.path.join(pdfium_dir, "licenses")))
    parts.append(f"  pdfium.dll {pdfium_ver} and the libraries in it\n")
    decoders = os.path.join(ROOT, "third_party", "video-decoders")
    pins = dict(line.split("=", 1) for line in read(os.path.join(decoders, "VERSION")).splitlines() if not line.startswith("#"))
    parts += [f"  {title.format(**pins)}\n" for title, _ in DECODERS[::2]]
    parts.append("  Rust standard library\n  MinGW-w64 runtime\n  ECMA-376 preset shape definitions\n")
    parts += [f"  {p['name']} {p['version']} ({p['license']})\n" for p in crates]
    parts.append("\n")

    body = read(os.path.join(pdfium_dir, "LICENSE.txt"))
    body = body.replace("See the licenses/ directory for their respective licenses.", "Their licenses follow.")
    parts.append(section(f"pdfium.dll {pdfium_ver} (build by github.com/bblanchon/pdfium-binaries)", body))
    for name in licenses:
        parts.append(section(f"pdfium.dll: {os.path.splitext(name)[0]}", read(os.path.join(pdfium_dir, "licenses", name))))

    for title, name in DECODERS:
        parts.append(section(title.format(**pins), read(os.path.join(decoders, name))))

    parts.append(
        section(
            "Rust standard library (MIT OR Apache-2.0; MIT chosen)",
            "Copyright (c) The Rust Project Contributors\n\n" + RUST_MIT,
        )
    )
    parts.append(section("MinGW-w64 runtime", read(os.path.join(ROOT, "third_party", "mingw-w64-runtime.txt"))))
    parts.append(section("ECMA-376 preset shape definitions", read(os.path.join(ROOT, "third_party", "ecma-376-preset-shapes.txt"))))

    for pkg in crates:
        chosen = choose(pkg["license"])
        texts = []
        for lic in chosen:
            texts += [read(f) for f in license_files(pkg, lic)]
        note = f"{pkg['license']}; " + " AND ".join(chosen) + " chosen" if chosen != [pkg["license"]] else pkg["license"]
        parts.append(section(f"{pkg['name']} {pkg['version']} ({note})", "\n".join(texts)))

    with open(OUT, "w", encoding="utf-8", newline="\r\n") as f:
        f.write("".join(parts))
    print(f"wrote {os.path.relpath(OUT, ROOT)}: {len(crates)} crates, {len(licenses)} pdfium licenses")


RUST_MIT = """\
Permission is hereby granted, free of charge, to any person obtaining a copy of this software and
associated documentation files (the "Software"), to deal in the Software without restriction,
including without limitation the rights to use, copy, modify, merge, publish, distribute,
sublicense, and/or sell copies of the Software, and to permit persons to whom the Software is
furnished to do so, subject to the following conditions:

The above copyright notice and this permission notice shall be included in all copies or
substantial portions of the Software.

THE SOFTWARE IS PROVIDED "AS IS", WITHOUT WARRANTY OF ANY KIND, EXPRESS OR IMPLIED, INCLUDING BUT
NOT LIMITED TO THE WARRANTIES OF MERCHANTABILITY, FITNESS FOR A PARTICULAR PURPOSE AND
NONINFRINGEMENT. IN NO EVENT SHALL THE AUTHORS OR COPYRIGHT HOLDERS BE LIABLE FOR ANY CLAIM, DAMAGES
OR OTHER LIABILITY, WHETHER IN AN ACTION OF CONTRACT, TORT OR OTHERWISE, ARISING FROM, OUT OF OR IN
CONNECTION WITH THE SOFTWARE OR THE USE OR OTHER DEALINGS IN THE SOFTWARE.
"""

if __name__ == "__main__":
    main()
