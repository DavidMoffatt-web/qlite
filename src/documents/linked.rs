//! Files that a previewed file names by path: a Markdown picture, an SVG `<image>`. Every reader
//! that opens such a file goes through a [`Check`], so there is one rule.
//!
//! Opening a path on another computer makes Windows sign in to it, which hands this user's
//! Windows credentials (an NTLM hash) to that computer. So a link is followed by itself only when
//! its author can't choose the computer:
//! - a path relative to the previewed file, or from the root of its drive or share: it stays on
//!   the computer the file was opened from;
//! - a drive letter (`C:\`, or a mapped drive such as `Z:\`): it reaches only a computer this
//!   user, or their administrator, mapped;
//! - the previewed file's own server (`\\fs01\...` from a file on `\\fs01`).
//!
//! A link to any other computer (`\\server\share`, `//server/share`, `\\?\UNC\...`, WebDAV's
//! `\\server@SSL\...`, `file://server/...`) is opened only if that server is trusted
//! (`[security] trusted_servers`) or the user chose to load it for this file. Otherwise it is
//! *skipped*, and the preview says so ([`super::link_strip`]). Web addresses and other schemes,
//! devices and named streams are never opened.
//!
//! Symbolic links and junctions on the way are read, not followed blindly: their targets are
//! judged by the same rule, so a link beside a file can't lead to another computer either.

use std::{
    path::{Component, Path, PathBuf},
    sync::Mutex,
};

/// Links followed through symbolic links or junctions before giving up.
const MAX_HOPS: usize = 8;

/// Where a link leads, before anything is opened.
#[derive(Debug, PartialEq, Eq)]
enum Place {
    /// Relative to the previewed file's folder (or the root of its drive or share).
    Relative(String),
    /// A drive letter path (`C:\...`), local or mapped.
    Drive(String),
    /// A path on a computer, by its host name (lower case, WebDAV's `@SSL@port` dropped).
    Server { host: String, path: String },
    /// Never opened.
    Never,
}

/// What a [`Check`] decided for one link.
#[derive(Debug, PartialEq, Eq)]
pub enum Target {
    /// Open this file.
    Open(PathBuf),
    /// On a computer that isn't trusted (its name, as `\\host`): not opened.
    Skipped(String),
    /// Not a file this preview opens (a web address, missing, a folder...).
    Never,
}

/// The servers links may reach without asking: the user's or administrator's
/// `trusted_servers`, and the ones the user chose to load for the file being shown.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Trusted {
    pub servers: Vec<String>,
    pub this_file: Vec<String>,
}

impl Trusted {
    /// Whether `host` (lower case) matches an entry: the same name, or a short name (`fs01`)
    /// whose full name it is (`fs01.corp.local`).
    fn has(&self, host: &str) -> bool {
        self.servers.iter().chain(&self.this_file).any(|e| {
            let e = e.trim().trim_start_matches(['\\', '/']).to_ascii_lowercase();
            !e.is_empty() && (host == e || (!e.contains('.') && host.strip_prefix(e.as_str()).is_some_and(|rest| rest.starts_with('.'))))
        })
    }
}

/// The links of one previewed file: where it is, who is trusted, and which servers it named
/// that were skipped.
pub struct Check {
    dir: PathBuf,
    /// The file whose links these are, when known: a Viewer in an AppContainer names it to the
    /// Helper, which opens the pictures.
    from: Option<PathBuf>,
    own_host: Option<String>,
    trusted: Trusted,
    skipped: Mutex<Vec<String>>,
}

impl Check {
    /// For a file in `dir`.
    pub fn new(dir: &Path, trusted: Trusted) -> Self {
        let own_host = match place(&dir.to_string_lossy()) {
            Place::Server { host, .. } => Some(host),
            _ => None,
        };
        Check { dir: dir.to_path_buf(), from: None, own_host, trusted, skipped: Mutex::new(Vec::new()) }
    }

    /// For the links of the file `path`.
    pub fn for_file(path: &Path, trusted: Trusted) -> Self {
        Check { from: Some(path.to_path_buf()), ..Check::new(path.parent().unwrap_or(Path::new("")), trusted) }
    }

    /// Opens a picture this check led to ([`Target::Open`]).
    pub fn open_picture(&self, path: &Path) -> std::io::Result<super::file_access::Opened> {
        super::file_access::open_picture(self.from.as_deref().unwrap_or(path), path)
    }

    /// A picture this check led to, whole, if it is at most `cap` bytes.
    pub fn read_picture(&self, path: &Path, cap: u64) -> Option<Vec<u8>> {
        use std::io::Read;
        let f = self.open_picture(path).ok()?;
        if f.metadata().ok()?.len() > cap {
            return None;
        }
        let mut out = Vec::new();
        f.take(cap).read_to_end(&mut out).ok()?;
        Some(out)
    }

    /// Where `link` leads, after following any symbolic links on the way. A skipped server is
    /// noted for [`skipped`](Self::skipped).
    pub fn resolve(&self, link: &str) -> Target {
        let target = match place(link) {
            Place::Never => Target::Never,
            Place::Relative(p) => self.walk(self.dir.clone(), PathBuf::from(p), 0),
            other => self.absolute(other, 0),
        };
        if let Target::Skipped(name) = &target {
            let mut s = self.skipped.lock().unwrap_or_else(|e| e.into_inner());
            if !s.contains(name) {
                s.push(name.clone());
            }
        }
        target
    }

    /// The file `link` names, if it is one this preview may open.
    pub fn file(&self, link: &str) -> Option<PathBuf> {
        match self.resolve(link) {
            Target::Open(p) => Some(p),
            _ => None,
        }
    }

    /// The servers skipped so far (`\\host`), in the order first met.
    pub fn skipped(&self) -> Vec<String> {
        self.skipped.lock().unwrap_or_else(|e| e.into_inner()).clone()
    }

    fn allowed(&self, host: &str) -> bool {
        self.own_host.as_deref() == Some(host) || self.trusted.has(host)
    }

    /// An absolute place: opened from its root, every step below it checked.
    fn absolute(&self, place: Place, hops: usize) -> Target {
        let path = match place {
            Place::Drive(p) => p,
            Place::Server { host, path } if self.allowed(&host) => path,
            Place::Server { host, .. } => return Target::Skipped(format!("\\\\{host}")),
            Place::Relative(_) | Place::Never => return Target::Never,
        };
        let path = PathBuf::from(path);
        let mut root = PathBuf::new();
        let mut rest = PathBuf::new();
        for c in path.components() {
            match c {
                Component::Prefix(_) | Component::RootDir if rest.as_os_str().is_empty() => root.push(c),
                _ => rest.push(c),
            }
        }
        self.walk(root, rest, hops)
    }

    /// `rest` below `start`, one step at a time: a step that is a symbolic link or junction is
    /// replaced by its target, judged as a link of its own. `start` itself is not checked: it
    /// is the previewed file's own folder, or a drive or share root already judged.
    fn walk(&self, start: PathBuf, rest: PathBuf, hops: usize) -> Target {
        // A Viewer in an AppContainer can't look at the steps: the Helper opens the picture,
        // and judges the whole way itself. Here only whether it opens.
        if super::file_access::brokered() {
            let path = start.join(rest);
            return if self.open_picture(&path).is_ok() { Target::Open(path) } else { Target::Never };
        }
        let mut cur = start;
        let mut parts = rest.components();
        while let Some(c) = parts.next() {
            cur.push(c);
            let Component::Normal(_) = c else { continue };
            let Ok(meta) = std::fs::symlink_metadata(&cur) else { return Target::Never };
            if !meta.is_symlink() {
                continue;
            }
            if hops >= MAX_HOPS {
                return Target::Never;
            }
            let Ok(to) = std::fs::read_link(&cur) else { return Target::Never };
            let rest: PathBuf = parts.collect();
            return match place(&to.to_string_lossy()) {
                Place::Never => Target::Never,
                Place::Relative(p) => {
                    // Relative to the link's own folder, and checked step by step too.
                    cur.pop();
                    self.walk(cur, PathBuf::from(p).join(rest), hops + 1)
                }
                absolute => match self.absolute(absolute, hops + 1) {
                    Target::Open(p) => self.walk(p, rest, hops + 1),
                    other => other,
                },
            };
        }
        if cur.is_file() {
            Target::Open(cur)
        } else {
            Target::Never
        }
    }
}

/// Where a link leads, read as Windows reads a path: either slash separates, and a URL is
/// percent-decoded and loses its `?query` and `#fragment`.
fn place(link: &str) -> Place {
    let link = link.trim();
    // `\\?\` (and `\??\`) start a path, not a query.
    let device = link.len() >= 4 && link.is_char_boundary(4) && matches!(&link[..4].replace('/', "\\")[..], r"\\?\" | r"\??\");
    let (head, tail) = if device { link.split_at(4) } else { ("", link) };
    let url = format!("{head}{}", tail.split(['?', '#']).next().unwrap_or(tail));
    let mut p = percent_decode(&url);
    if p.contains('\0') {
        return Place::Never;
    }
    // file: URLs: file:///C:/x is C:\x, file://server/share/x is \\server\share\x.
    if p.len() >= 5 && p.is_char_boundary(5) && p[..5].eq_ignore_ascii_case("file:") {
        let rest = p[5..].replace('\\', "/");
        let rest = rest.strip_prefix("//").unwrap_or(&rest);
        let rest = rest.strip_prefix("localhost/").map(|r| format!("/{r}")).unwrap_or_else(|| rest.to_string());
        p = match rest.strip_prefix('/') {
            Some(local) if is_drive(local) => local.to_string(),
            Some(_) => return Place::Never,
            None => format!("//{rest}"),
        };
    } else if scheme(&p) {
        return Place::Never;
    }
    let n = p.replace('/', "\\");
    if n.is_empty() {
        return Place::Never;
    }
    let lower = n.to_ascii_lowercase();
    if let Some(rest) = lower.strip_prefix(r"\\?\unc\").or_else(|| lower.strip_prefix(r"\??\unc\")) {
        return server(&n[n.len() - rest.len()..]);
    }
    if let Some(rest) = n.strip_prefix(r"\\?\").or_else(|| n.strip_prefix(r"\??\")) {
        return if is_drive(rest) { drive(rest) } else { Place::Never };
    }
    if let Some(rest) = n.strip_prefix(r"\\") {
        return server(rest);
    }
    if is_drive(&n) {
        return drive(&n);
    }
    if n.contains(':') {
        // A named stream.
        return Place::Never;
    }
    // Relative, or from the root of the file's own drive or share (`\images\a.png`). Off
    // Windows, where only tests run, `\` is no separator.
    Place::Relative(if cfg!(windows) { n } else { p })
}

/// `X:` at the start.
fn is_drive(p: &str) -> bool {
    let b = p.as_bytes();
    b.len() >= 2 && b[0].is_ascii_alphabetic() && b[1] == b':'
}

/// A drive path; any colon after the drive's is a named stream.
fn drive(p: &str) -> Place {
    if p[2..].contains(':') {
        Place::Never
    } else {
        Place::Drive(p.replace('/', "\\"))
    }
}

/// `host\share\...` after the leading `\\`.
fn server(rest: &str) -> Place {
    let host = rest.split('\\').next().unwrap_or("");
    // WebDAV: \\host@SSL@443\..., \\host@80\...
    let name = host.split('@').next().unwrap_or("").to_ascii_lowercase();
    if name.is_empty() || name == "." || name == "?" || rest[host.len()..].contains(':') {
        return Place::Never;
    }
    Place::Server { host: name, path: format!(r"\\{rest}") }
}

/// A URL scheme at the start (`http:`, `data:`...): two or more characters before a colon, so
/// a drive letter isn't one.
fn scheme(p: &str) -> bool {
    let Some((s, _)) = p.split_once(':') else { return false };
    s.len() >= 2 && s.starts_with(|c: char| c.is_ascii_alphabetic()) && s.chars().all(|c| c.is_ascii_alphanumeric() || "+-.".contains(c))
}

fn percent_decode(s: &str) -> String {
    let b = s.as_bytes();
    let mut out = Vec::with_capacity(b.len());
    let mut i = 0;
    while i < b.len() {
        if b[i] == b'%' {
            if let Some(v) = s.get(i + 1..i + 3).and_then(|h| u8::from_str_radix(h, 16).ok()) {
                out.push(v);
                i += 3;
                continue;
            }
        }
        out.push(b[i]);
        i += 1;
    }
    String::from_utf8_lossy(&out).into_owned()
}

/// True if the file at `path` has a Mark of the Web from the Internet or Restricted zone: it was
/// downloaded, or saved from an email. Read from its `Zone.Identifier` stream; off Windows,
/// where there are no streams, nothing has one.
pub fn from_internet(path: &Path) -> bool {
    if !cfg!(windows) {
        return false;
    }
    let mut stream = path.as_os_str().to_owned();
    stream.push(crate::copy_out::ZONE_STREAM);
    let Ok(bytes) = super::file_access::read(Path::new(&stream)) else { return false };
    let text = String::from_utf8_lossy(&bytes[..bytes.len().min(crate::copy_out::MARK_CAP)]).into_owned();
    crate::copy_out::zone_id(&text).is_some_and(|z| z >= crate::copy_out::INTERNET)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn rel(s: &str) -> Place {
        Place::Relative(s.to_string())
    }

    fn srv(host: &str, path: &str) -> Place {
        Place::Server { host: host.to_string(), path: path.to_string() }
    }

    #[test]
    fn relative_links() {
        assert_eq!(place("pic.png"), rel("pic.png"));
        assert_eq!(place("images/chart.png"), rel(if cfg!(windows) { r"images\chart.png" } else { "images/chart.png" }));
        assert_eq!(place(" my%20photo.jpg?v=2#top "), rel("my photo.jpg"));
        assert_eq!(place("../shared/logo.svg"), rel(if cfg!(windows) { r"..\shared\logo.svg" } else { "../shared/logo.svg" }));
    }

    #[test]
    fn drive_links() {
        assert_eq!(place(r"C:\pics\a.png"), Place::Drive(r"C:\pics\a.png".into()));
        assert_eq!(place("z:/logos/a.png"), Place::Drive(r"z:\logos\a.png".into()));
        assert_eq!(place("file:///C:/pics/a%20b.png"), Place::Drive(r"C:\pics\a b.png".into()));
        assert_eq!(place("file://localhost/C:/a.png"), Place::Drive(r"C:\a.png".into()));
        assert_eq!(place(r"\\?\C:\a.png"), Place::Drive(r"C:\a.png".into()));
        assert_eq!(place(r"\??\D:\target"), Place::Drive(r"D:\target".into()));
    }

    #[test]
    fn server_links() {
        assert_eq!(place(r"\\Server\share\a.png"), srv("server", r"\\Server\share\a.png"));
        assert_eq!(place("//server/share/a.png"), srv("server", r"\\server\share\a.png"));
        assert_eq!(place(r"\/server/share/a.png"), srv("server", r"\\server\share\a.png"));
        assert_eq!(place(r"\\?\UNC\server\share\a.png"), srv("server", r"\\server\share\a.png"));
        assert_eq!(place(r"\??\UNC\server\share"), srv("server", r"\\server\share"));
        assert_eq!(place(r"\\server@SSL\DavWWWRoot\a.png"), srv("server", r"\\server@SSL\DavWWWRoot\a.png"));
        assert_eq!(place(r"\\server@SSL@443\x"), srv("server", r"\\server@SSL@443\x"));
        assert_eq!(place("%5C%5Cserver%5Cshare%5Ca.png"), srv("server", r"\\server\share\a.png"));
        assert_eq!(place("%5c%5cserver/a.png"), srv("server", r"\\server\a.png"));
        assert_eq!(place("%2F%2Fserver/share/a.png"), srv("server", r"\\server\share\a.png"));
        assert_eq!(place("file://server/share/a.png"), srv("server", r"\\server\share\a.png"));
        assert_eq!(place(r"file:\\server\share\a.png"), srv("server", r"\\server\share\a.png"));
        assert_eq!(place("FILE://Server/x"), srv("server", r"\\Server\x"));
        assert_eq!(place(r"\\10.0.0.5\x"), srv("10.0.0.5", r"\\10.0.0.5\x"));
    }

    #[test]
    fn never_opened() {
        for link in [
            r"\\.\pipe\x",
            r"\\?\GLOBALROOT\Device\x",
            r"\\\share\x",
            "http://example.com/a.png",
            "https://example.com/a.png",
            "HTTPS://example.com/a.png",
            "ms-settings:display",
            "data:image/png;base64,AAAA",
            "file:///home/a.png",
            "a.png:stream",
            r"C:\a.png:stream",
            r"\\server\share\a.png:stream",
            "",
            "   ",
            "?x",
            "#frag",
            "a%00.png",
        ] {
            assert_eq!(place(link), Place::Never, "{link:?} must never be opened");
        }
    }

    #[test]
    fn trusted_servers_match_by_name() {
        let t = Trusted { servers: vec!["FS01".into(), r"\\files.corp.local".into(), "10.0.0.5".into()], this_file: vec![] };
        assert!(t.has("fs01"));
        assert!(t.has("fs01.corp.local"), "a short name trusts its full name");
        assert!(t.has("files.corp.local"));
        assert!(t.has("10.0.0.5"));
        assert!(!t.has("files"), "a full name doesn't trust the short one");
        assert!(!t.has("fs011"));
        assert!(!t.has("evil-fs01"));
        assert!(!t.has("10.0.0.50"));
        assert!(!Trusted::default().has("fs01"));
    }

    #[test]
    fn other_servers_are_skipped_and_noted() {
        let dir = Path::new(env!("CARGO_MANIFEST_DIR"));
        let check = Check::new(dir, Trusted::default());
        assert_eq!(check.resolve("Cargo.toml"), Target::Open(dir.join("Cargo.toml")));
        assert_eq!(check.resolve("missing.toml"), Target::Never);
        assert_eq!(check.resolve("src"), Target::Never, "a folder is not a file");
        assert_eq!(check.resolve(r"\\evil\share\a.png"), Target::Skipped(r"\\evil".into()));
        assert_eq!(check.resolve("//Evil/share/b.png"), Target::Skipped(r"\\evil".into()));
        assert_eq!(check.resolve("file://other/x.png"), Target::Skipped(r"\\other".into()));
        assert_eq!(check.resolve("https://evil/a.png"), Target::Never);
        assert_eq!(check.skipped(), vec![r"\\evil".to_string(), r"\\other".to_string()]);
    }

    #[test]
    fn a_files_own_server_and_trusted_ones_are_not_skipped() {
        // Nothing is there from here, so allowed links end as Never (looked for), not Skipped.
        let check = Check::new(Path::new(r"\\fs01\share\docs"), Trusted { servers: vec!["fs02".into()], this_file: vec!["fs03".into()] });
        assert_eq!(check.resolve(r"\\FS01\other\a.png"), Target::Never);
        assert_eq!(check.resolve(r"\\fs02\x\a.png"), Target::Never);
        assert_eq!(check.resolve(r"\\fs03\x\a.png"), Target::Never);
        assert_eq!(check.resolve(r"\\fs04\x\a.png"), Target::Skipped(r"\\fs04".into()));
        assert_eq!(check.skipped(), vec![r"\\fs04".to_string()]);
    }
}
