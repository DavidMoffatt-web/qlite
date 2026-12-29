//! Updating qlite from its GitHub releases: the platform-free half. Reading the newest tag from
//! the redirect `releases/latest` answers with (or, for the Beta and Test channels, the newest
//! fitting pre-release from the releases feed), comparing versions, checking a download against
//! `SHA256SUMS.txt`, picking the four files out of the release zip, and swapping them into
//! qlite's folder (and back, for an administrator's rollback). The network and the window are
//! in `src/win/update.rs`, the administrator's `--admin-update` in `src/win/admin_update.rs`,
//! and only those processes ever use the network: the Helper never does.

use crate::cut::Cut;
use crate::{lang::t, tf};
use std::{
    io::{Cursor, Read, Write},
    path::{Path, PathBuf},
};

pub mod admin_words;
pub mod offer;
pub mod run;

/// Where `releases/latest` redirects to the newest published release.
pub const LATEST_URL: &str = "https://github.com/DavidMoffatt-web/qlite/releases/latest";
/// The releases feed: the newest releases, pre-releases included (unlike `releases/latest`),
/// newest first. A plain github.com page like `releases/latest`, so not under the API's
/// per-address limit that shared hosts run into. Read only for the Beta and Test channels.
pub const FEED_URL: &str = "https://github.com/DavidMoffatt-web/qlite/releases.atom";
/// The feed holds the last ten releases with their notes: well under this.
pub const MAX_FEED: usize = 1 << 20;
/// A new issue on the public repository, for feedback on a beta or test build.
const NEW_ISSUE: &str = "https://github.com/DavidMoffatt-web/qlite/issues/new";
/// The licences, as shipped in the repository.
pub const LICENCES_URL: &str = "https://github.com/DavidMoffatt-web/qlite/blob/main/THIRD-PARTY-NOTICES.txt";
const RELEASES: &str = "/DavidMoffatt-web/qlite/releases";

/// The running version.
pub const CURRENT: &str = env!("CARGO_PKG_VERSION");

/// The only files an update replaces, by exact name, inside the release zip's top folder and
/// in qlite's folder.
pub const FILES: [&str; 4] = ["qlite.exe", "pdfium.dll", "THIRD-PARTY-NOTICES.txt", "LICENSE.txt"];
/// The two that are in use while qlite runs: the old copy is renamed aside (`<name>.old`)
/// and the new one written under the name.
const SWAPPED: [&str; 2] = ["qlite.exe", "pdfium.dll"];

/// The most a download, or one file inside it, may be.
pub const MAX_DOWNLOAD: usize = 64 << 20;
/// `SHA256SUMS.txt` is a line per file.
pub const MAX_SUMS: usize = 64 << 10;

/// Which builds the update check offers: stable releases only, or beta pre-releases as well,
/// or test pre-releases too (`[updates] channel`). Ordered by how much is taken.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, PartialOrd, Ord)]
pub enum Channel {
    #[default]
    Stable,
    Beta,
    Test,
}

impl Channel {
    pub const ALL: [Channel; 3] = [Channel::Stable, Channel::Beta, Channel::Test];

    /// The name in the settings file and in a pre-release's version (`-beta.N`, `-test.N`).
    pub fn name(self) -> &'static str {
        match self {
            Channel::Stable => "stable",
            Channel::Beta => "beta",
            Channel::Test => "test",
        }
    }

    pub fn from_name(name: &str) -> Option<Channel> {
        Channel::ALL.into_iter().find(|c| c.name().eq_ignore_ascii_case(name))
    }

    /// Whether this channel offers `v`: every channel takes stable releases, Beta takes beta
    /// builds too, Test takes both kinds of pre-release.
    pub fn takes(self, v: Version) -> bool {
        v.3.map_or(true, |pre| pre.channel <= self)
    }
}

/// What makes a version a pre-release: `-beta.N` or `-test.N`, N counting up as builds are made.
///
/// Test and beta builds share one count (the public build's run number), so the higher N is the
/// later build whichever it is: `n` comes first, for the comparison.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub struct Pre {
    pub n: u32,
    /// Beta or Test (never Stable).
    pub channel: Channel,
}

/// A release number, `major.minor.patch`, with `-beta.N` or `-test.N` after it for a
/// pre-release. Compared numerically: a pre-release comes before the release of the same number,
/// and one pre-release before another by when it was built (see [`Pre`]). Semantic versioning
/// would put every test build after every beta, and someone who moved from Test to Beta would
/// never be offered another beta.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Version(pub u32, pub u32, pub u32, pub Option<Pre>);

impl Ord for Version {
    fn cmp(&self, other: &Self) -> std::cmp::Ordering {
        (self.0, self.1, self.2).cmp(&(other.0, other.1, other.2)).then_with(|| match (self.3, other.3) {
            (None, None) => std::cmp::Ordering::Equal,
            (None, Some(_)) => std::cmp::Ordering::Greater,
            (Some(_), None) => std::cmp::Ordering::Less,
            (Some(a), Some(b)) => a.cmp(&b),
        })
    }
}

impl PartialOrd for Version {
    fn partial_cmp(&self, other: &Self) -> Option<std::cmp::Ordering> {
        Some(self.cmp(other))
    }
}

/// A whole number written plainly: digits only, no sign or leading `+`.
fn number(p: &str) -> Option<u32> {
    (!p.is_empty() && p.bytes().all(|b| b.is_ascii_digit())).then(|| p.parse::<u32>().ok()).flatten()
}

impl Version {
    /// A stable release.
    pub const fn stable(major: u32, minor: u32, patch: u32) -> Version {
        Version(major, minor, patch, None)
    }

    /// `1.2.3`, `1.2.3-beta.4` or `1.2.3-test.4` (no `v`, no other suffix).
    pub fn parse(s: &str) -> Option<Version> {
        let (release, pre) = match s.split_once('-') {
            Some((release, pre)) => {
                let (channel, n) = pre.split_once('.')?;
                let channel = Channel::from_name(channel).filter(|c| *c != Channel::Stable && c.name() == channel)?;
                (release, Some(Pre { channel, n: number(n)? }))
            }
            None => (s, None),
        };
        let mut parts = release.split('.').map(number);
        let v = Version(parts.next()??, parts.next()??, parts.next()??, pre);
        parts.next().is_none().then_some(v)
    }

    /// Whether this is a beta or test build.
    pub fn is_pre(self) -> bool {
        self.3.is_some()
    }

    /// The running version.
    pub fn current() -> Option<Version> {
        Version::parse(CURRENT)
    }

    /// The release tag, `v1.2.3`.
    pub fn tag(self) -> String {
        format!("v{self}")
    }

    /// The release's page, with its notes.
    pub fn release_page(self) -> String {
        format!("https://github.com/DavidMoffatt-web/qlite/releases/tag/{}", self.tag())
    }

    pub fn zip_name(self) -> String {
        format!("qlite-{self}-win-x64.zip")
    }

    pub fn asset_url(self, name: &str) -> String {
        format!("https://github.com/DavidMoffatt-web/qlite/releases/download/{}/{name}", self.tag())
    }
}

impl std::fmt::Display for Version {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "{}.{}.{}", self.0, self.1, self.2)?;
        match self.3 {
            Some(pre) => write!(f, "-{}.{}", pre.channel.name(), pre.n),
            None => Ok(()),
        }
    }
}

/// Whether `latest` is strictly newer than the running version. An unreadable running
/// version never offers an update.
pub fn is_newer(latest: Version) -> bool {
    Version::current().is_some_and(|now| latest > now)
}

/// The files a release must have before it is offered. The public build attaches them a few
/// minutes after the release is published, and until then Update now would find nothing.
pub fn needed_assets(v: Version) -> [String; 2] {
    [v.zip_name(), "SHA256SUMS.txt".to_string()]
}

/// Whether a release file is there, from the status its download address answers with when the
/// redirect isn't followed: GitHub sends a file it has on to its asset host and answers 404 for
/// one it hasn't. None: any other answer, which says neither.
pub fn asset_present(status: u32) -> Option<bool> {
    match status {
        301 | 302 | 303 | 307 | 308 => Some(true),
        404 => Some(false),
        _ => None,
    }
}

/// "Updated from qlite 1.0.0 to 1.1.0."
pub fn updated_text(from: Version) -> String {
    tf!("Updated from qlite {from} to {version}.", from, version = CURRENT)
}

/// A release's page without `https://`, for the settings window to show.
pub fn release_text(v: Version) -> String {
    v.release_page().trim_start_matches("https://").to_string()
}

/// The settings window's update line once a check has `found` the latest release (or why
/// it couldn't), and whether it is an error. `updated_from`: the check runs right after an
/// update from that version, which the line says first, whatever the check found.
/// `cant_update`: an update was refused here before (the folder can't be written).
pub fn checked_text(found: &Result<Version, String>, updated_from: Option<Version>, cant_update: bool) -> (String, bool) {
    let (text, error) = match found {
        Ok(v) if is_newer(*v) && cant_update => (tf!("qlite {version} is available. Can't update here. Download it from {address}", version = v, address = release_text(*v)), true),
        Ok(v) if is_newer(*v) => (tf!("qlite {version} is available.\nRelease page: {address}", version = v, address = release_text(*v)), false),
        Ok(_) if updated_from.is_some() => (t("You're up to date.").to_string(), false),
        Ok(_) => (t("You have the latest version.").to_string(), false),
        Err(why) => (tf!("Couldn't check for updates: {why}", why), true),
    };
    match updated_from {
        // A failed check goes on a line of its own, below the update's.
        Some(from) if found.is_err() => (format!("{}\n{text}", updated_text(from)), error),
        Some(from) => (format!("{} {text}", updated_text(from)), error),
        None => (text, error),
    }
}

/// What `--admin-update` without a zip does with GitHub's latest release `latest`.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum LatestStep {
    Install,
    /// The same version is installed already.
    UpToDate,
    /// The latest is older than what is installed: refused.
    Downgrade,
}

/// [`LatestStep`] for `latest` against `current` (an unreadable running version installs).
pub fn latest_step(latest: Version, current: Option<Version>) -> LatestStep {
    match current {
        Some(now) if latest < now => LatestStep::Downgrade,
        Some(now) if latest == now => LatestStep::UpToDate,
        _ => LatestStep::Install,
    }
}

/// The version in the `Location` header of the `releases/latest` redirect: an address under
/// this repository's `releases/tag/` ending in `vX.Y.Z`, absolute or not.
pub fn tag_from_location(location: &str) -> Option<Version> {
    let location = location.trim();
    let path = match location.get(..18) {
        Some(h) if h.eq_ignore_ascii_case("https://github.com") => location.cut(18..),
        _ if location.starts_with('/') => location,
        _ => return None,
    };
    let prefix = format!("{RELEASES}/tag/");
    let rest = path.get(..prefix.len()).filter(|p| p.eq_ignore_ascii_case(&prefix)).map(|_| path.cut(prefix.len()..))?;
    let tag = rest.split(['?', '#']).next()?;
    Version::parse(tag.strip_prefix('v')?)
}

/// The newest release in the releases feed that `channel` takes: the versions of every link to
/// one of this repository's `releases/tag/vX.Y.Z` pages. None if it lists none.
///
/// A test build goes before a beta of the same number, even a later one: a beta is a test build
/// promoted, so on Test it would only be the same build again.
pub fn newest_in_feed(feed: &str, channel: Channel) -> Option<Version> {
    let marker = format!("{RELEASES}/tag/v");
    let rank = |v: Version| ((v.0, v.1, v.2), !v.is_pre(), v.3.map(|pre| (pre.channel, pre.n)));
    let mut newest: Option<Version> = None;
    for (at, _) in feed.match_indices(&marker) {
        let rest = feed.cut(at + marker.len()..);
        let end = rest.find(|c: char| !(c.is_ascii_alphanumeric() || c == '.' || c == '-')).unwrap_or(rest.len());
        if let Some(v) = Version::parse(rest.cut(..end)).filter(|v| channel.takes(*v)) {
            if newest.map_or(true, |best| rank(v) > rank(best)) {
                newest = Some(v);
            }
        }
    }
    newest
}

/// A new GitHub issue for feedback on this build, filled in with its version and channel.
pub fn feedback_url() -> String {
    let channel = Version::current().and_then(|v| v.3).map_or("stable", |p| p.channel.name());
    let title = format!("Feedback on qlite {CURRENT}");
    let body = format!("qlite {CURRENT} ({channel} build)\n\nWhat happened, and what did you expect?\n");
    format!("{NEW_ISSUE}?title={}&body={}", query_escape(&title), query_escape(&body))
}

/// `s` for a query string: everything but letters, digits and `-._~` as `%XX`.
fn query_escape(s: &str) -> String {
    let mut out = String::new();
    for b in s.bytes() {
        if b.is_ascii_alphanumeric() || b"-._~".contains(&b) {
            out.push(b as char);
        } else {
            out.push_str(&format!("%{b:02X}"));
        }
    }
    out
}

/// The address a redirect leads to, or None if it must not be followed: only `https://` and
/// paths on the same host are.
pub fn resolve_location(current_url: &str, location: &str) -> Option<String> {
    let location = location.trim();
    if location.get(..8).is_some_and(|s| s.eq_ignore_ascii_case("https://")) {
        return Some(location.to_string());
    }
    if location.starts_with('/') && !location.starts_with("//") {
        let (host, _) = split_https(current_url)?;
        return Some(format!("https://{host}{location}"));
    }
    None
}

/// `https://host/path?query` as (host, path with query). Only plain https on the default
/// port: anything else is refused.
pub fn split_https(url: &str) -> Option<(&str, &str)> {
    let rest = url.get(..8).filter(|s| s.eq_ignore_ascii_case("https://")).map(|_| url.cut(8..))?;
    let end = rest.find(['/', '?', '#']).unwrap_or(rest.len());
    let (host, path) = rest.split_at(end);
    let host_ok = !host.is_empty() && host.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'.' || b == b'-');
    let path = path.split('#').next().unwrap_or("");
    host_ok.then_some((host, if path.is_empty() { "/" } else if path.starts_with('?') { return None } else { path }))
}

// SHA-256 (FIPS 180-4). In-house so the settings process needs no crypto library, and checked
// against the published test vectors.

const K: [u32; 64] = [
    0x428a2f98, 0x71374491, 0xb5c0fbcf, 0xe9b5dba5, 0x3956c25b, 0x59f111f1, 0x923f82a4, 0xab1c5ed5, 0xd807aa98, 0x12835b01, 0x243185be, 0x550c7dc3,
    0x72be5d74, 0x80deb1fe, 0x9bdc06a7, 0xc19bf174, 0xe49b69c1, 0xefbe4786, 0x0fc19dc6, 0x240ca1cc, 0x2de92c6f, 0x4a7484aa, 0x5cb0a9dc, 0x76f988da,
    0x983e5152, 0xa831c66d, 0xb00327c8, 0xbf597fc7, 0xc6e00bf3, 0xd5a79147, 0x06ca6351, 0x14292967, 0x27b70a85, 0x2e1b2138, 0x4d2c6dfc, 0x53380d13,
    0x650a7354, 0x766a0abb, 0x81c2c92e, 0x92722c85, 0xa2bfe8a1, 0xa81a664b, 0xc24b8b70, 0xc76c51a3, 0xd192e819, 0xd6990624, 0xf40e3585, 0x106aa070,
    0x19a4c116, 0x1e376c08, 0x2748774c, 0x34b0bcb5, 0x391c0cb3, 0x4ed8aa4a, 0x5b9cca4f, 0x682e6ff3, 0x748f82ee, 0x78a5636f, 0x84c87814, 0x8cc70208,
    0x90befffa, 0xa4506ceb, 0xbef9a3f7, 0xc67178f2,
];

fn compress(h: &mut [u32; 8], block: &[u8]) {
    let mut w = [0u32; 64];
    for (i, c) in block.chunks_exact(4).enumerate() {
        w[i] = u32::from_be_bytes([c[0], c[1], c[2], c[3]]);
    }
    for i in 16..64 {
        let s0 = w[i - 15].rotate_right(7) ^ w[i - 15].rotate_right(18) ^ (w[i - 15] >> 3);
        let s1 = w[i - 2].rotate_right(17) ^ w[i - 2].rotate_right(19) ^ (w[i - 2] >> 10);
        w[i] = w[i - 16].wrapping_add(s0).wrapping_add(w[i - 7]).wrapping_add(s1);
    }
    let [mut a, mut b, mut c, mut d, mut e, mut f, mut g, mut hh] = *h;
    for i in 0..64 {
        let s1 = e.rotate_right(6) ^ e.rotate_right(11) ^ e.rotate_right(25);
        let ch = (e & f) ^ (!e & g);
        let t1 = hh.wrapping_add(s1).wrapping_add(ch).wrapping_add(K[i]).wrapping_add(w[i]);
        let s0 = a.rotate_right(2) ^ a.rotate_right(13) ^ a.rotate_right(22);
        let maj = (a & b) ^ (a & c) ^ (b & c);
        let t2 = s0.wrapping_add(maj);
        (hh, g, f, e, d, c, b, a) = (g, f, e, d.wrapping_add(t1), c, b, a, t1.wrapping_add(t2));
    }
    for (x, y) in h.iter_mut().zip([a, b, c, d, e, f, g, hh]) {
        *x = x.wrapping_add(y);
    }
}

pub fn sha256(data: &[u8]) -> [u8; 32] {
    let mut s = Sha256::new();
    s.update(data);
    s.finish()
}

/// SHA-256 fed a piece at a time, so a big file can be hashed through a small buffer.
#[derive(Clone)]
pub struct Sha256 {
    h: [u32; 8],
    block: [u8; 64],
    /// Bytes waiting in `block`.
    filled: usize,
    len: u64,
}

impl Default for Sha256 {
    fn default() -> Self {
        Self::new()
    }
}

impl Sha256 {
    pub fn new() -> Self {
        Sha256 {
            h: [0x6a09e667, 0xbb67ae85, 0x3c6ef372, 0xa54ff53a, 0x510e527f, 0x9b05688c, 0x1f83d9ab, 0x5be0cd19],
            block: [0; 64],
            filled: 0,
            len: 0,
        }
    }

    pub fn update(&mut self, mut data: &[u8]) {
        self.len = self.len.wrapping_add(data.len() as u64);
        if self.filled > 0 {
            let take = (64 - self.filled).min(data.len());
            self.block[self.filled..self.filled + take].copy_from_slice(&data[..take]);
            self.filled += take;
            data = &data[take..];
            if self.filled < 64 {
                return;
            }
            let block = self.block;
            compress(&mut self.h, &block);
            self.filled = 0;
        }
        let mut blocks = data.chunks_exact(64);
        for block in &mut blocks {
            compress(&mut self.h, block);
        }
        let rest = blocks.remainder();
        self.block[..rest.len()].copy_from_slice(rest);
        self.filled = rest.len();
    }

    pub fn finish(mut self) -> [u8; 32] {
        // The rest, then 0x80, zeros and the bit length: one or two more blocks.
        let bits = self.len.wrapping_mul(8);
        let mut tail = [0u8; 128];
        tail[..self.filled].copy_from_slice(&self.block[..self.filled]);
        tail[self.filled] = 0x80;
        let len = if self.filled < 56 { 64 } else { 128 };
        tail[len - 8..len].copy_from_slice(&bits.to_be_bytes());
        for block in tail[..len].chunks_exact(64) {
            compress(&mut self.h, block);
        }
        let mut out = [0u8; 32];
        for (o, v) in out.chunks_exact_mut(4).zip(self.h) {
            o.copy_from_slice(&v.to_be_bytes());
        }
        out
    }
}

/// The digest listed for `name` in a `SHA256SUMS.txt` (lines of `<64 hex>  <file name>`, as
/// `sha256sum` writes them).
pub fn digest_for(sums: &str, name: &str) -> Option<[u8; 32]> {
    sums.lines().find_map(|line| {
        let (hex, file) = line.trim().split_once(char::is_whitespace)?;
        let file = file.trim_start().trim_start_matches('*');
        (file == name).then(|| from_hex(hex)).flatten()
    })
}

/// 64 hex digits (either case) as 32 bytes.
pub fn from_hex(s: &str) -> Option<[u8; 32]> {
    if s.len() != 64 || !s.is_ascii() {
        return None;
    }
    let mut out = [0u8; 32];
    for (o, pair) in out.iter_mut().zip(s.as_bytes().chunks_exact(2)) {
        *o = u8::from_str_radix(std::str::from_utf8(pair).ok()?, 16).ok()?;
    }
    Some(out)
}

/// Whether a zip entry name stays inside the archive: no `..` or `.` parts, no absolute path,
/// drive letter, backslash or empty part.
pub fn entry_is_safe(name: &str) -> bool {
    let trimmed = name.strip_suffix('/').unwrap_or(name);
    !trimmed.is_empty()
        && !trimmed.contains(['\\', ':', '\0'])
        && trimmed.split('/').all(|part| !part.is_empty() && part != "." && part != "..")
}

/// The files to install, by index into `names`: the entries `qlite-X.Y.Z/<name>` for each of
/// [`FILES`]. Err if any entry name is unsafe (the whole archive is refused), a file is listed
/// twice, or `qlite.exe` or `pdfium.dll` is missing.
pub fn pick_entries(names: &[String], version: Version) -> Result<Vec<(usize, &'static str)>, String> {
    if let Some(bad) = names.iter().find(|n| !entry_is_safe(n)) {
        return Err(format!("the download has an unsafe file name ({bad:?})"));
    }
    let top = format!("qlite-{version}/");
    let mut picked = Vec::new();
    for want in FILES {
        let mut found = names.iter().enumerate().filter(|(_, n)| n.strip_prefix(top.as_str()) == Some(want));
        match (found.next(), found.next()) {
            (Some((i, _)), None) => picked.push((i, want)),
            (None, _) if !SWAPPED.contains(&want) => {}
            (None, _) => return Err(format!("the download has no {want}")),
            _ => return Err(format!("the download has {want} twice")),
        }
    }
    Ok(picked)
}

/// The release's version, from the zip's entry names: they all sit under one top folder,
/// `qlite-X.Y.Z/`.
pub fn version_from_entries(names: &[String]) -> Result<Version, String> {
    if let Some(bad) = names.iter().find(|n| !entry_is_safe(n)) {
        return Err(format!("the download has an unsafe file name ({bad:?})"));
    }
    let mut tops = names.iter().map(|n| n.split('/').next().unwrap_or(""));
    let first = tops.next().ok_or_else(|| "the zip is empty".to_string())?;
    if tops.any(|t| t != first) {
        return Err("the zip has more than one top folder".to_string());
    }
    first.strip_prefix("qlite-").and_then(Version::parse).ok_or_else(|| format!("the zip's folder {first:?} isn't qlite-X.Y.Z"))
}

/// Release files read into memory: (name, contents).
pub type Files = Vec<(&'static str, Vec<u8>)>;

type Archive<'a> = zip::ZipArchive<Cursor<&'a [u8]>>;

fn open_zip(zip_bytes: &[u8]) -> Result<(Archive<'_>, Vec<String>), String> {
    let mut archive = zip::ZipArchive::new(Cursor::new(zip_bytes)).map_err(|e| format!("the download isn't a zip ({e})"))?;
    let names: Vec<String> = (0..archive.len())
        .map(|i| archive.by_index_raw(i).and_then(|f| f.name().map(|n| n.into_owned())))
        .collect::<Result<_, _>>()
        .map_err(|e| format!("the zip can't be read ({e})"))?;
    Ok((archive, names))
}

/// The four files out of the release zip, read into memory: (name, contents).
pub fn extract(zip_bytes: &[u8], version: Version) -> Result<Files, String> {
    let (archive, names) = open_zip(zip_bytes)?;
    unpack(archive, &names, version)
}

/// [`extract`] for a zip whose version isn't known beforehand: it is the one its top folder
/// names.
pub fn extract_any(zip_bytes: &[u8]) -> Result<(Version, Files), String> {
    let (archive, names) = open_zip(zip_bytes)?;
    let version = version_from_entries(&names)?;
    Ok((version, unpack(archive, &names, version)?))
}

fn unpack(mut archive: Archive<'_>, names: &[String], version: Version) -> Result<Files, String> {
    let mut files = Vec::new();
    for (i, name) in pick_entries(names, version)? {
        let entry = archive.by_index(i).map_err(|e| format!("{name} can't be read from the zip ({e})"))?;
        let mut bytes = Vec::new();
        entry.take(MAX_DOWNLOAD as u64 + 1).read_to_end(&mut bytes).map_err(|e| format!("{name} can't be read from the zip ({e})"))?;
        if bytes.len() > MAX_DOWNLOAD {
            return Err(format!("{name} in the zip is too large"));
        }
        // A program file that isn't one stops the update before anything is replaced.
        if SWAPPED.contains(&name) && !bytes.starts_with(b"MZ") {
            return Err(format!("{name} in the zip isn't a Windows program"));
        }
        files.push((name, bytes));
    }
    Ok(files)
}

/// Checks the zip `zip` (named `name`) against the line for `name` in `sums`, the text of a
/// `SHA256SUMS.txt`. Err says why it must not be installed.
pub fn verify(zip: &[u8], name: &str, sums: &str) -> Result<(), String> {
    let want = digest_for(sums, name).ok_or_else(|| format!("SHA256SUMS.txt doesn't list {name}"))?;
    if sha256(zip) != want {
        return Err("The download doesn't match its checksum, so it wasn't installed.".to_string());
    }
    Ok(())
}

/// A file of at most `cap` bytes, read whole; Err says what was wrong, naming `path`.
fn read_capped(path: &Path, cap: usize) -> Result<Vec<u8>, String> {
    let file = std::fs::File::open(path).map_err(|e| format!("can't read {}: {e}", path.display()))?;
    let mut bytes = Vec::new();
    file.take(cap as u64 + 1).read_to_end(&mut bytes).map_err(|e| format!("can't read {}: {e}", path.display()))?;
    if bytes.len() > cap {
        return Err(format!("{} is larger than expected", path.display()));
    }
    Ok(bytes)
}

/// A release zip on disk (local or on a share), checked against the `SHA256SUMS.txt` in the
/// same folder and unpacked: its version and the four files. Refused if the sums file is
/// missing, doesn't list the zip, or doesn't match.
pub fn open_local(zip: &Path) -> Result<(Version, Files), String> {
    let name = zip.file_name().and_then(|n| n.to_str()).ok_or_else(|| format!("can't read the name of {}", zip.display()))?;
    let sums_path = zip.with_file_name("SHA256SUMS.txt");
    let sums = read_capped(&sums_path, MAX_SUMS).map_err(|e| format!("{e}; qlite won't install a zip without its SHA256SUMS.txt beside it"))?;
    let bytes = read_capped(zip, MAX_DOWNLOAD)?;
    verify(&bytes, name, &String::from_utf8_lossy(&sums))?;
    extract_any(&bytes)
}

/// What was seen of a file, for a Helper to tell whether `qlite.exe` is still the file it
/// started from: which file it is (volume and index, which a rename keeps and a replacement
/// changes), and how big and how new.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct FileId {
    pub serial: u32,
    pub index: u64,
    pub size: u64,
    pub written: u64,
}

impl FileId {
    /// Whether both are the same file: the same volume and index; where a file system gives
    /// none (index 0), the same size and time.
    pub fn same_file(&self, other: &FileId) -> bool {
        if self.index != 0 || other.index != 0 {
            (self.serial, self.index) == (other.serial, other.index)
        } else {
            (self.size, self.written) == (other.size, other.written)
        }
    }

    /// Whether the file at the path this one was found at is now `now` and no longer this
    /// one: replaced by another, or gone (renamed aside, the new one not there yet).
    pub fn replaced_by(&self, now: Option<&FileId>) -> bool {
        now.is_none_or(|now| !self.same_file(now))
    }
}

/// What `qlite.exe --admin-update` exits with.
pub mod exit {
    pub const OK: i32 = 0;
    /// Arguments that don't go together (a zip and `--rollback`).
    pub const USAGE: i32 = 1;
    /// The folder can't be written by this user: run it from an administrator prompt.
    pub const NOT_WRITABLE: i32 = 2;
    /// The zip or its `SHA256SUMS.txt` is missing, unreadable, doesn't match or isn't a release.
    pub const SOURCE: i32 = 3;
    /// GitHub couldn't be reached, or the download didn't check out.
    pub const DOWNLOAD: i32 = 4;
    /// The files couldn't be swapped (whatever moved was put back), or this isn't `qlite.exe`.
    pub const INSTALL: i32 = 5;
    /// `--rollback` with no previous version beside qlite.exe.
    pub const NO_PREVIOUS: i32 = 6;
    /// GitHub's latest release is older than this copy: nothing was installed. (`--rollback`,
    /// or a zip of the older release, goes back on purpose.)
    pub const DOWNGRADE: i32 = 7;
}

/// Why [`install`] stopped.
#[derive(Debug, PartialEq, Eq)]
pub enum InstallError {
    /// Windows refused to write or rename in the folder: the user can't change it. Nothing
    /// was replaced.
    NotWritable,
    /// Anything else. Whatever was swapped has been put back (or the text says it couldn't).
    Failed(String),
}

fn io_failed(what: &str, e: std::io::Error) -> InstallError {
    InstallError::Failed(format!("{what}: {e}"))
}

/// Why the update lock couldn't be taken.
enum LockFail {
    /// Another update (or rollback) holds it.
    Busy,
    Denied,
    Other(std::io::Error),
}

/// The exclusive lock on a folder's update: `qlite-update.lock` held open for as long as this
/// value lives, with no one else allowed to open it. The empty file is left behind (qlite
/// deletes nothing); it is only ever opened, never read or written.
pub struct UpdateLock(#[allow(dead_code)] std::fs::File);

/// The lock file's name, beside qlite.exe.
pub const LOCK_FILE: &str = "qlite-update.lock";

fn lock(dir: &Path) -> Result<UpdateLock, LockFail> {
    let mut options = std::fs::OpenOptions::new();
    options.write(true).create(true).truncate(false);
    // Share mode 0: a second opener is refused while this one is open (Windows only; other
    // platforms have no such open, and the lock is then only a name).
    #[cfg(windows)]
    std::os::windows::fs::OpenOptionsExt::share_mode(&mut options, 0);
    match options.open(dir.join(LOCK_FILE)) {
        Ok(f) => Ok(UpdateLock(f)),
        // ERROR_SHARING_VIOLATION, ERROR_LOCK_VIOLATION
        Err(e) if matches!(e.raw_os_error(), Some(32 | 33)) => Err(LockFail::Busy),
        Err(e) if e.kind() == std::io::ErrorKind::PermissionDenied => Err(LockFail::Denied),
        Err(e) => Err(LockFail::Other(e)),
    }
}

const BUSY: &str = "another update is running in this folder (qlite-update.lock is in use); try again when it has finished";

/// Whether `existing`, the bytes of a text file already in qlite's folder, is the one qlite
/// shipped (so an update may replace it) rather than a file of the user's that happens to
/// have the name. `THIRD-PARTY-NOTICES.txt` says "qlite"; `LICENSE.txt` is the GPL-3.0 text.
pub fn text_file_is_qlites(name: &str, existing: &[u8]) -> bool {
    let text = String::from_utf8_lossy(existing);
    match name {
        "THIRD-PARTY-NOTICES.txt" => text.to_ascii_lowercase().contains("qlite"),
        "LICENSE.txt" => text.trim_start_matches('\u{feff}').trim_start().starts_with("GNU GENERAL PUBLIC LICENSE"),
        _ => false,
    }
}

/// Whether the file at `path` is a Windows program (starts with `MZ`): Ok(false) for any other
/// file, however short; Err if it can't be opened, NotFound when nothing is there. The one test
/// every "is this one of qlite's programs" check uses.
pub fn program_at(path: &Path) -> std::io::Result<bool> {
    let mut head = Vec::with_capacity(2);
    std::fs::File::open(path)?.take(2).read_to_end(&mut head)?;
    Ok(head == b"MZ")
}

/// Ok if nothing is at `path` or it is a program: a name a rename may land on.
fn free_or_program(path: &Path) -> bool {
    match program_at(path) {
        Ok(is) => is,
        Err(e) => e.kind() == std::io::ErrorKind::NotFound,
    }
}

/// Whether `path` may be overwritten by a rename: nothing is there, or it starts with `MZ`
/// (an old qlite program or dll). Anything else is somebody's file.
fn overwritable_program(path: &Path) -> Result<(), InstallError> {
    let name = path.file_name().map_or_else(String::new, |n| n.to_string_lossy().into_owned());
    match free_or_program(path) {
        true => Ok(()),
        false => Err(InstallError::Failed(format!(
            "{name} is in the way and isn't a qlite program, so nothing was changed. Move or rename it, then update again"
        ))),
    }
}

/// Replaces `files` (names from [`FILES`]) in `dir`; returns what it left alone, if anything.
///
/// Nothing is replaced that isn't qlite's: an existing `.old` is overwritten only if it is a
/// program (starts with `MZ`), checked before anything is touched, and `LICENSE.txt` and
/// `THIRD-PARTY-NOTICES.txt` only if they are absent or qlite's own ([`text_file_is_qlites`]);
/// any other is left as it is and named in the result.
///
/// Each new file is written first as `<name>.new-<process id>` (a new file, never over one
/// that exists), so a full disk or a refusal costs nothing already installed. Then
/// `qlite.exe` and `pdfium.dll`, which stay in use while qlite runs, are renamed to
/// `<name>.old` and replaced by their new copy; if any rename fails the `.old` files are
/// renamed back. Only once that has worked are the text files put in place, so a failed swap
/// leaves nothing half done. The `.old` files are left for the next Helper to clean up
/// (`update_cleanup`). The whole install holds [`LOCK_FILE`]. If it stops, the `.new-<process
/// id>` files this install wrote are removed again: they are the only files it ever removes,
/// and only ones it made itself.
pub fn install(dir: &Path, files: &[(&str, Vec<u8>)]) -> Result<Vec<String>, InstallError> {
    install_with(dir, files, &mut || {})
}

/// [`install`], calling `before_swap` once everything is checked, the lock is held and the new
/// files are written, just before the first file is replaced: the moment Update now closes
/// the Previews, so a refused or failed update leaves them open.
pub fn install_with(dir: &Path, files: &[(&str, Vec<u8>)], before_swap: &mut dyn FnMut()) -> Result<Vec<String>, InstallError> {
    if let Some((name, _)) = files.iter().find(|(n, _)| !FILES.contains(n)) {
        return Err(InstallError::Failed(format!("{name} isn't one of qlite's files")));
    }
    let _lock = lock(dir).map_err(|e| match e {
        LockFail::Busy => InstallError::Failed(BUSY.to_string()),
        LockFail::Denied => InstallError::NotWritable,
        LockFail::Other(e) => io_failed("couldn't take the update lock", e),
    })?;
    let at = |name: &str, ext: &str| dir.join(format!("{name}{ext}"));
    // Everything that could make this stop is looked at before anything is written.
    let programs = || files.iter().filter(|(n, _)| SWAPPED.contains(n));
    for (name, _) in programs() {
        overwritable_program(&at(name, ".old"))?;
    }
    let mut left_alone: Vec<String> = Vec::new();
    let mut texts: Vec<&(&str, Vec<u8>)> = Vec::new();
    for entry in files.iter().filter(|(n, _)| !SWAPPED.contains(n)) {
        let name = entry.0;
        match read_capped(&at(name, ""), MAX_TEXT) {
            Err(_) if !at(name, "").exists() => texts.push(entry),
            Ok(existing) if text_file_is_qlites(name, &existing) => texts.push(entry),
            Ok(_) => left_alone.push(format!("{name} was left as it is: it isn't qlite's")),
            Err(e) => left_alone.push(format!("{name} was left as it is: {e}")),
        }
    }
    let tag = std::process::id();
    let temp = |name: &str| at(name, &format!(".new-{tag}"));
    // The temp files this install made, removed if it stops. Each was made new (`create_new`)
    // by this process, so nothing of anyone else's can be among them.
    let mut made = Made(Vec::new());
    for (name, bytes) in programs().chain(texts.iter().copied()) {
        let path = temp(name);
        let mut write = || -> std::io::Result<()> {
            let mut f = std::fs::OpenOptions::new().write(true).create_new(true).open(&path)?;
            made.0.push(path.clone());
            f.write_all(bytes)?;
            f.sync_all()
        };
        write().map_err(|e| match e.kind() {
            std::io::ErrorKind::PermissionDenied => InstallError::NotWritable,
            _ => io_failed(&format!("couldn't write {name}.new-{tag}"), e),
        })?;
    }
    before_swap();
    let mut aside: Vec<&str> = Vec::new();
    if let Err(e) = swap(dir, files, tag, &mut aside) {
        let mut stuck = Vec::new();
        for name in aside.into_iter().rev() {
            if let Err(e) = std::fs::rename(at(name, ".old"), at(name, "")) {
                stuck.push(format!("{name}.old: {e}"));
            }
        }
        return match stuck.is_empty() {
            true => Err(e),
            false => Err(InstallError::Failed(format!("the update failed and couldn't put back {}", stuck.join(", ")))),
        };
    }
    // The programs are in: now the documents.
    for (name, _) in texts {
        if let Err(e) = std::fs::rename(temp(name), at(name, "")) {
            left_alone.push(format!("{name} wasn't replaced: {e}"));
        }
    }
    Ok(left_alone)
}

/// Temp files an install wrote; whichever of them are still there when it ends are removed.
/// After a full install none are (each was renamed into place), unless a text file couldn't
/// be, and then its copy goes too.
struct Made(Vec<PathBuf>);

impl Drop for Made {
    fn drop(&mut self) {
        for path in &self.0 {
            let _ = std::fs::remove_file(path);
        }
    }
}

/// The most of an existing text file that is read to tell whether it is qlite's.
const MAX_TEXT: usize = 8 << 20;

/// The program files' half of [`install`]: each name moved aside is pushed to `aside`.
fn swap<'a>(dir: &Path, files: &'a [(&'a str, Vec<u8>)], tag: u32, aside: &mut Vec<&'a str>) -> Result<(), InstallError> {
    let at = |name: &str, ext: &str| dir.join(format!("{name}{ext}"));
    let programs = || files.iter().map(|(n, _)| *n).filter(|n| SWAPPED.contains(n));
    for name in programs() {
        if !at(name, "").exists() {
            continue;
        }
        std::fs::rename(at(name, ""), at(name, ".old")).map_err(|e| match e.kind() {
            // The folder may be fine and the last update's copy still in use.
            std::io::ErrorKind::PermissionDenied if at(name, ".old").exists() => InstallError::Failed(format!(
                "{name}.old from the last update is still in use; close qlite's previews and try again in a minute"
            )),
            std::io::ErrorKind::PermissionDenied if aside.is_empty() => InstallError::NotWritable,
            _ => io_failed(&format!("couldn't move {name} aside"), e),
        })?;
        aside.push(name);
    }
    for name in programs() {
        std::fs::rename(at(name, &format!(".new-{tag}")), at(name, "")).map_err(|e| io_failed(&format!("couldn't put the new {name} in place"), e))?;
    }
    Ok(())
}

/// Why [`rollback`] stopped.
#[derive(Debug, PartialEq, Eq)]
pub enum RollbackError {
    /// There is no previous version beside qlite.exe to go back to. Nothing was changed.
    NoPrevious(String),
    /// Windows refused to rename in the folder. Nothing was changed.
    NotWritable,
    /// Anything else; whatever was swapped has been put back.
    Failed(String),
}

fn at(dir: &Path, name: &str, ext: &str) -> PathBuf {
    dir.join(format!("{name}{ext}"))
}

/// Swaps `name` and `name.old` (through `name.swap`): the one in use becomes `.old` and the
/// old one the real name. Done again it swaps back. Only renames: nothing is deleted, and
/// nothing that exists is replaced but a `.swap` left by an interrupted rollback, and only if
/// that is a program (starts with `MZ`).
fn toggle(dir: &Path, name: &str) -> std::io::Result<()> {
    let (cur, old, tmp) = (at(dir, name, ""), at(dir, name, ".old"), at(dir, name, ".swap"));
    swap_is_free(&tmp)?;
    std::fs::rename(&cur, &tmp)?;
    if let Err(e) = std::fs::rename(&old, &cur) {
        let _ = std::fs::rename(&tmp, &cur);
        return Err(e);
    }
    if let Err(e) = std::fs::rename(&tmp, &old) {
        let _ = std::fs::rename(&cur, &old);
        let _ = std::fs::rename(&tmp, &cur);
        return Err(e);
    }
    Ok(())
}

/// Ok if nothing is at `tmp` (a `.swap` name) or it is a program.
fn swap_is_free(tmp: &Path) -> std::io::Result<()> {
    match free_or_program(tmp) {
        true => Ok(()),
        false => Err(std::io::Error::other(format!("{} is in the way and isn't a qlite program", tmp.display()))),
    }
}

/// Goes back to the previous version: `qlite.exe.old` and `pdfium.dll.old` become the real
/// files and the current ones become `.old`, so doing it twice returns to where it began.
/// Refused unless both `.old` files are there and are programs.
pub fn rollback(dir: &Path) -> Result<(), RollbackError> {
    let _lock = lock(dir).map_err(|e| match e {
        LockFail::Busy => RollbackError::Failed(BUSY.to_string()),
        LockFail::Denied => RollbackError::NotWritable,
        LockFail::Other(e) => RollbackError::Failed(format!("couldn't take the update lock: {e}")),
    })?;
    for name in SWAPPED {
        if let Err(e) = swap_is_free(&at(dir, name, ".swap")) {
            return Err(RollbackError::Failed(e.to_string()));
        }
        match program_at(&at(dir, name, ".old")) {
            Ok(true) => {}
            Ok(false) => return Err(RollbackError::Failed(format!("{name}.old isn't a Windows program"))),
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => {
                return Err(RollbackError::NoPrevious(format!("there is no {name}.old beside qlite.exe, so there is no previous version to go back to")))
            }
            Err(e) => return Err(RollbackError::Failed(format!("can't read {name}.old: {e}"))),
        }
    }
    let mut done: Vec<&str> = Vec::new();
    for name in SWAPPED {
        if let Err(e) = toggle(dir, name) {
            let undone = done.iter().rev().all(|n| toggle(dir, n).is_ok());
            return Err(match e.kind() {
                std::io::ErrorKind::PermissionDenied if done.is_empty() => RollbackError::NotWritable,
                _ if !undone => RollbackError::Failed(format!("couldn't go back ({name}: {e}) and couldn't put the first file back; check {} by hand", dir.display())),
                _ => RollbackError::Failed(format!("couldn't swap {name} with {name}.old: {e}")),
            });
        }
        done.push(name);
    }
    Ok(())
}

/// One line of the administrator's update log.
pub struct LogEntry<'a> {
    /// Seconds since the Unix epoch.
    pub time: u64,
    pub user: &'a str,
    /// `update` or `rollback`.
    pub action: &'a str,
    pub from: &'a str,
    pub to: &'a str,
    /// The zip's path, `GitHub`, or the folder rolled back in.
    pub source: &'a str,
    /// `ok`, or why not.
    pub result: &'a str,
}

/// What was found at `%ProgramData%\qlite`, for [`log_place`].
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum FolderState {
    Missing,
    /// There, an administrator's, and not a link.
    Trusted,
    /// There, but a user's or a link: anyone could have made it.
    Untrusted,
}

/// Where the administrator's update log goes.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum LogPlace {
    /// `%ProgramData%\qlite\update.log`, in the folder as it is.
    ProgramData,
    /// The same, after making the folder (only an elevated process does).
    CreateProgramData,
    /// [`LOG_BESIDE`] in qlite's own folder, which the update just proved writable.
    BesideExe,
}

/// The log's name beside qlite.exe when `%ProgramData%\qlite` can't be used.
pub const LOG_BESIDE: &str = "qlite-update.log";

/// `%ProgramData%\qlite` is only used if it is already an administrator's; a missing one is
/// made only by an elevated process (otherwise any user could make it first and own it).
pub fn log_place(folder: FolderState, elevated: bool) -> LogPlace {
    match (folder, elevated) {
        (FolderState::Trusted, _) => LogPlace::ProgramData,
        (FolderState::Missing, true) => LogPlace::CreateProgramData,
        _ => LogPlace::BesideExe,
    }
}

/// `secs` since the Unix epoch as `2026-12-06T14:03:09Z`.
pub fn utc(secs: u64) -> String {
    let (days, rest) = ((secs / 86_400) as i64, secs % 86_400);
    // Days to a calendar date (Howard Hinnant's civil_from_days).
    let z = days + 719_468;
    let era = z.div_euclid(146_097);
    let doe = z.rem_euclid(146_097);
    let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let day = doy - (153 * mp + 2) / 5 + 1;
    let month = if mp < 10 { mp + 3 } else { mp - 9 };
    let year = yoe + era * 400 + i64::from(month <= 2);
    format!("{year:04}-{month:02}-{day:02}T{:02}:{:02}:{:02}Z", rest / 3600, rest % 3600 / 60, rest % 60)
}

/// The log line for `e`: tab-separated (time, user, action, `from -> to`, source, result),
/// with tabs and line breaks inside a field turned into spaces.
pub fn log_line(e: &LogEntry) -> String {
    let clean = |s: &str| s.chars().map(|c| if c.is_control() { ' ' } else { c }).collect::<String>();
    format!("{}\t{}\t{}\t{} -> {}\t{}\t{}", utc(e.time), clean(e.user), clean(e.action), clean(e.from), clean(e.to), clean(e.source), clean(e.result))
}

/// Adds `line` to the log `file`, opened for appending (on Windows through a handle that was
/// checked first, see `win::trust::open_checked`), in one write.
pub fn append_log(file: &mut impl Write, line: &str) -> std::io::Result<()> {
    file.write_all(format!("{line}\n").as_bytes())
}

/// One user's qlite on a shared host, for the administrator's update window: who, and
/// whether any of their qlite processes still runs the files an update or rollback renamed
/// aside (their tray waits for their open previews to close, then moves over).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Running {
    pub user: String,
    pub on_old: bool,
}

/// What the administrator's update window says about the users running qlite. `swapped`:
/// an update or rollback has run in this window, so "on the old files" means waiting to move.
pub fn running_text(users: &[Running], swapped: bool) -> String {
    let names = |list: &[&Running]| list.iter().map(|r| r.user.as_str()).collect::<Vec<_>>().join(", ");
    let n = users.len();
    let people = |n: usize| if n == 1 { "1 user".to_string() } else { format!("{n} users") };
    if n == 0 {
        return "qlite isn't running for anyone right now.".to_string();
    }
    let all: Vec<&Running> = users.iter().collect();
    if !swapped {
        return format!("qlite is running for {}: {}.", people(n), names(&all));
    }
    let waiting: Vec<&Running> = users.iter().filter(|r| r.on_old).collect();
    if waiting.is_empty() {
        return format!("qlite is running for {}, all on the new version.", people(n));
    }
    format!(
        "qlite is running for {}: {} moved over, {} waiting for their previews to close ({}).",
        people(n),
        n - waiting.len(),
        waiting.len(),
        names(&waiting)
    )
}
