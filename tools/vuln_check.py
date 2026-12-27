#!/usr/bin/env python3
"""Checks qlite's third-party code for known vulnerabilities. Run it before every release.

    python3 tools/vuln_check.py

Three checks:

1. Rust crates: `cargo audit` reads Cargo.lock against the RustSec advisory database. Every
   crate compiled into qlite.exe is in Cargo.lock. Needs cargo-audit
   (`cargo install cargo-audit --locked`).
2. pdfium.dll: compares the bblanchon/pdfium-binaries build named in third_party/pdfium/VERSION
   with the newest release, and lists PDFium CVEs (from a sparse clone of
   github/advisory-database, cached in target/) that the bundled build may lack. A Chrome CVE
   names the Chrome release that fixed it, not a PDFium build, so this is a judgement: a CVE
   counts as fixed when the bundled build comes from a later branch than the fix and was built
   after that Chrome release ("# Built" line in third_party/pdfium/SHA256SUMS). For any other,
   update pdfium.dll (replace third_party/pdfium/ with the matching pdfium-binaries release).
3. The AV1 and VP9 decoders in qlite.exe: compares the dav1d and libvpx releases named in
   third_party/video-decoders/VERSION with the newest tags, and lists every advisory published
   since a release that names its library. Read each one: only the decoders are built, not the
   encoders or VP8. If one applies, put the fixed release in VERSION and build again.

Exit status, added up: 0 when clean, 1 when cargo audit reports a vulnerability, 2 when pdfium
has advisories newer than the bundled build, 4 when a video decoder may. Warnings (unmaintained or yanked crates,
a newer pdfium release with no new advisory, a check that could not reach the network) are
printed but do not fail the run. Windows' own codecs (HEIC, HEVC, WebP, video, audio) are patched
by Windows Update and are not checked here.
"""

import datetime
import json
import os
import re
import shutil
import subprocess
import sys

ROOT = os.path.dirname(os.path.dirname(os.path.abspath(__file__)))
PDFIUM_REPO = "bblanchon/pdfium-binaries"
# Days between a Chrome stable release and its CVEs appearing as advisories (usually 1 to 2).
CHROME_TO_ADVISORY_DAYS = 2
ADVISORIES_WEB = "https://github.com/advisories?query=pdfium+sort%3Apublished-desc"


def cargo_audit():
    """Returns the number of vulnerabilities found (0 when the check could not run)."""
    print("== Rust crates (cargo audit, RustSec)")
    if shutil.which("cargo-audit") is None:
        print("  WARNING: cargo-audit is not installed: cargo install cargo-audit --locked")
        return 0
    out = subprocess.run(["cargo", "audit", "--json"], cwd=ROOT, capture_output=True, text=True)
    try:
        report = json.loads(out.stdout)
    except json.JSONDecodeError:
        print("  WARNING: cargo audit did not run:\n" + out.stderr.strip())
        return 0
    print(f"  {report['lockfile']['dependency-count']} crates in Cargo.lock, "
          f"{report['database']['advisory-count']} advisories in the database")
    vulns = report["vulnerabilities"]["list"]
    for v in vulns:
        a, p = v["advisory"], v["package"]
        fixed = ", ".join(v.get("versions", {}).get("patched", [])) or "no fixed version"
        print(f"  VULNERABLE: {p['name']} {p['version']}: {a['id']} {a['title']} (fixed in {fixed}) {a.get('url') or ''}")
    for kind, warnings in report["warnings"].items():
        for w in warnings:
            p, a = w["package"], w.get("advisory") or {}
            print(f"  warning ({kind}): {p['name']} {p['version']} {a.get('id', '')} {a.get('title', '')}".rstrip())
    if not vulns:
        print("  no known vulnerabilities")
    return len(vulns)


def advisory_months(since):
    """advisories/unreviewed/YYYY/MM folders from the month of `since` (a date) to today."""
    y, m = since.year, since.month
    today = datetime.date.today()
    while (y, m) <= (today.year, today.month):
        yield f"advisories/unreviewed/{y}/{m:02d}/"
        y, m = (y + 1, 1) if m == 12 else (y, m + 1)


def read_advisories(since, wanted):
    """Advisories published since the month of `since` whose text `wanted` accepts, from a sparse clone of github/advisory-database
    (Chrome's CVEs are unreviewed advisories there, filed by month published). Plain git over
    github.com, so it works where the advisory API and web search are blocked."""
    db = os.path.join(ROOT, "target", "advisory-database")
    url = "https://github.com/github/advisory-database.git"
    if not os.path.isdir(os.path.join(db, ".git")):
        os.makedirs(os.path.dirname(db), exist_ok=True)
        git("clone", "-q", "--depth", "1", "--filter=blob:none", "--no-checkout", "--sparse", url, db)
    else:
        git("-C", db, "fetch", "-q", "--depth", "1", "origin", "HEAD")
        git("-C", db, "reset", "-q", "--soft", "FETCH_HEAD")
    git("-C", db, "sparse-checkout", "set", "--no-cone", *advisory_months(since))
    git("-C", db, "checkout", "-q", "-f", "HEAD")
    found = []
    for folder in advisory_months(since):
        for dirpath, _, files in os.walk(os.path.join(db, folder)):
            for name in files:
                if not name.endswith(".json"):
                    continue
                with open(os.path.join(dirpath, name), encoding="utf-8") as f:
                    a = json.load(f)
                details = a.get("details") or a.get("summary") or ""
                if wanted(details.lower()):
                    found.append(a)
    return sorted(found, key=lambda a: a["published"])


def git(*args):
    subprocess.run(["git", *args], check=True, timeout=600, capture_output=True, text=True)


def pdfium():
    """Returns the number of PDFium advisories the bundled build may lack."""
    print("== pdfium.dll")
    here = os.path.join(ROOT, "third_party", "pdfium")
    version = open(os.path.join(here, "VERSION")).read()
    build = int(re.search(r"^BUILD=(\d+)", version, re.M).group(1))
    major = re.search(r"^MAJOR=(\d+)", version, re.M).group(1)
    built = re.search(r"^# Built (\d{4}-\d\d-\d\d)", open(os.path.join(here, "SHA256SUMS")).read(), re.M)
    print(f"  bundled: chromium/{build} (PDFium {major}.0.{build}.0)" + (f", built {built.group(1)}" if built else ""))

    try:
        tags = subprocess.run(["git", "ls-remote", "--tags", f"https://github.com/{PDFIUM_REPO}.git", "chromium/*"],
                              capture_output=True, text=True, timeout=60, check=True).stdout
        builds = sorted({int(m) for m in re.findall(r"refs/tags/chromium/(\d+)$", tags, re.M)})
        newer = [b for b in builds if b > build]
        if newer:
            print(f"  newer releases: {', '.join(f'chromium/{b}' for b in newer)} "
                  f"(https://github.com/{PDFIUM_REPO}/releases/tag/chromium/{newer[-1]})")
        else:
            print("  up to date with the newest release")
    except (OSError, subprocess.SubprocessError) as e:
        print(f"  WARNING: could not list pdfium releases: {e}")

    if not built:
        print("  WARNING: third_party/pdfium/SHA256SUMS has no '# Built YYYY-MM-DD' line; cannot date the build")
        return 0
    built = datetime.date.fromisoformat(built.group(1))
    try:
        # Only Chrome's own entries count, not apps that merely use PDFium.
        advisories = read_advisories(built - datetime.timedelta(days=60), lambda text: "pdfium in google chrome" in text)
    except (OSError, subprocess.SubprocessError) as e:
        print(f"  WARNING: could not read the advisory database ({e}); check by hand: {ADVISORIES_WEB}")
        return 0

    # A Chrome CVE names the Chrome release that fixed it ("prior to 159.0.8154.58"), and its
    # advisory appears a day or two after that release. The bundled build likely has the fix when
    # it comes from a later branch than the fix's and was built after that Chrome release.
    missing = 0
    for a in advisories:
        details = a.get("details") or ""
        fixed = re.search(r"prior to (\d+)\.0\.(\d+)\.\d+", details)
        released = datetime.date.fromisoformat(a["published"][:10]) - datetime.timedelta(days=CHROME_TO_ADVISORY_DAYS)
        likely_fixed = fixed is not None and int(fixed.group(2)) < build and released <= built
        if likely_fixed:
            continue
        missing += 1
        cve = next((x for x in a.get("aliases", []) if x.startswith("CVE-")), a["id"])
        severity = (a.get("database_specific") or {}).get("severity", "?")
        print(f"  MAY LACK FIX: {a['published'][:10]} {cve} {severity}: {details.split(' allowed ')[0]} "
              f"https://github.com/advisories/{a['id']}")
    if not missing:
        print(f"  {len(advisories)} PDFium advisories since {built - datetime.timedelta(days=60)}, all likely fixed in the bundled build")
    return missing


def video_decoders():
    """Returns the number of advisories that name dav1d or libvpx and are newer than the release
    qlite is built from."""
    print("== dav1d and libvpx (AV1 and VP9 decoders)")
    text = open(os.path.join(ROOT, "third_party", "video-decoders", "VERSION")).read()
    pins = dict(re.findall(r"^(\w+)=(.+)$", text, re.M))
    found = 0
    for name, repo in (("dav1d", "videolan/dav1d"), ("libvpx", "webmproject/libvpx")):
        have, date = pins[name.upper()], datetime.date.fromisoformat(pins[name.upper() + "_DATE"])
        print(f"  {name} {have}, released {date}")
        number = lambda tag: [int(n) for n in tag.lstrip("v").split(".")]
        try:
            tags = subprocess.run(["git", "ls-remote", "--tags", "--refs", f"https://github.com/{repo}.git"],
                                  capture_output=True, text=True, timeout=60, check=True).stdout
            newer = [t for t in re.findall(r"refs/tags/(v?\d+\.\d+\.\d+)$", tags, re.M) if number(t) > number(have)]
            print(f"  newer releases: {', '.join(sorted(newer, key=number))}" if newer else "  up to date with the newest release")
        except (OSError, subprocess.SubprocessError) as e:
            print(f"  WARNING: could not list {name} releases: {e}")
        try:
            advisories = read_advisories(date, lambda text: name in text)
        except (OSError, subprocess.SubprocessError) as e:
            print(f"  WARNING: could not read the advisory database ({e}); check by hand: https://github.com/advisories?query={name}")
            continue
        for a in advisories:
            if a["published"][:10] < date.isoformat():
                continue
            found += 1
            cve = next((x for x in a.get("aliases", []) if x.startswith("CVE-")), a["id"])
            details = " ".join((a.get("details") or "").split())
            print(f"  READ THIS: {a['published'][:10]} {cve}: {details[:200]} https://github.com/advisories/{a['id']}")
    if not found:
        print("  no advisory names either since those releases")
    return found


def main():
    status = 0
    if cargo_audit():
        status |= 1
    if pdfium():
        status |= 2
    if video_decoders():
        status |= 4
    print("== Windows codecs (HEIC, HEVC, WebP, media): patched by Windows Update, not checked here")
    sys.exit(status)


if __name__ == "__main__":
    main()
