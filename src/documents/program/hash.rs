//! A program's SHA-256, for its card: worked out on a background thread after the card has
//! painted, through a small buffer so memory stays flat on a big installer, and stopped as
//! soon as the preview closes or moves on. If a checksum file sits next to the program
//! (`SHA256SUMS`, `<name>.sha256` ...), the digest it lists is compared.
//!
//! Nothing here touches the network. The card's "Look up on VirusTotal" link only opens a
//! page in the browser (see `platform::look_up_hash`).

use std::{
    io::Read,
    path::Path,
    sync::atomic::{AtomicBool, Ordering},
};

use crate::update::{from_hex, Sha256};

/// Bigger files are only hashed when asked (the card offers "Work it out"): SHA-256 runs at a
/// few hundred MB a second on one core, and a shared host's other users feel a longer run.
pub const AUTO_MAX: u64 = 512 * 1024 * 1024;

/// The read buffer: all the memory hashing takes, whatever the file's size.
const BUFFER: usize = 64 * 1024;

/// Checksum files bigger than this are not read.
pub const MAX_SUMS: u64 = 1024 * 1024;

/// Checksum files looked for next to the program, in this order. `{}` is the program's name.
const SUM_FILES: &[&str] = &["{}.sha256", "{}.sha256sum", "{}.sha256.txt", "SHA256SUMS", "SHA256SUMS.txt", "sha256sums.txt", "checksums.txt"];

/// Where the card's SHA-256 row is.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Hash {
    /// Switched off in the settings (`[program] hash`): no row, and the file isn't read.
    Off,
    /// Being worked out.
    Working,
    /// Not started, for the reason given. The card offers to start it.
    Waiting(Wait),
    /// Lower-case hex, and what a checksum file next to it says, if there is one that lists it.
    Done { hex: String, check: Option<Check> },
    /// Couldn't be worked out: why, in words.
    Failed(String),
}

/// Why a hash waits to be asked for.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Wait {
    /// The file is over [`AUTO_MAX`].
    Big,
    /// The file is on a network drive or share: reading it all would cross the network.
    Network,
}

/// A checksum file's verdict.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Check {
    /// The checksum file (named) lists this digest for the program.
    Matches(String),
    /// The checksum file (named) lists another digest for it.
    Differs(String),
}

/// The SHA-256 of the file at `path`. `Ok(None)` if `cancel` was set before it finished.
pub fn hash_file(path: &Path, cancel: &AtomicBool) -> Result<Option<[u8; 32]>, String> {
    let meta = crate::documents::file_access::metadata(path).map_err(|e| format!("the file can't be read ({e})"))?;
    if super::super::cloud_only(&meta) {
        return Err("the file is only in the cloud, and reading it would download it".to_string());
    }
    let mut file = crate::documents::file_access::open(path).map_err(|e| format!("the file can't be read ({e})"))?;
    let mut buf = vec![0u8; BUFFER];
    let mut sha = Sha256::new();
    loop {
        if cancel.load(Ordering::Relaxed) {
            return Ok(None);
        }
        match file.read(&mut buf) {
            Ok(0) => return Ok(Some(sha.finish())),
            Ok(n) => sha.update(&buf[..n]),
            Err(e) if e.kind() == std::io::ErrorKind::Interrupted => {}
            Err(e) => return Err(format!("the file can't be read ({e})")),
        }
    }
}

/// Lower-case hex.
pub fn hex(digest: &[u8]) -> String {
    digest.iter().map(|b| format!("{b:02x}")).collect()
}

/// Works out the hash of the program at `path` and compares it with a checksum file beside it.
/// `None` if cancelled.
pub fn work_out(path: &Path, cancel: &AtomicBool) -> Option<Hash> {
    match hash_file(path, cancel) {
        Ok(Some(digest)) => {
            let check = listed(path).map(|(file, want)| if want == digest { Check::Matches(file) } else { Check::Differs(file) });
            Some(Hash::Done { hex: hex(&digest), check })
        }
        Ok(None) => None,
        Err(why) => Some(Hash::Failed(why)),
    }
}

/// Whether `name` is one of the checksum files [`listed`] reads for the program `program`
/// (both file names, case ignored as Windows does).
pub fn is_sums_file(program: &str, name: &str) -> bool {
    SUM_FILES.iter().any(|pattern| pattern.replace("{}", program).eq_ignore_ascii_case(name))
}

/// The digest a checksum file next to `path` lists for it, with that file's name. The first
/// file (in [`SUM_FILES`] order) that lists the program wins.
pub fn listed(path: &Path) -> Option<(String, [u8; 32])> {
    let name = path.file_name()?.to_str()?;
    let dir = path.parent()?;
    SUM_FILES.iter().find_map(|pattern| {
        let file = pattern.replace("{}", name);
        let own = pattern.starts_with("{}");
        let text = read_small(&dir.join(&file))?;
        digest_in(&text, name, own).map(|d| (file, d))
    })
}

/// A small text file's contents; `None` if it is missing, big, cloud-only or not text.
fn read_small(path: &Path) -> Option<String> {
    let file = crate::documents::file_access::open(path).ok()?;
    let meta = file.metadata().ok()?;
    if !meta.is_file() || meta.len() > MAX_SUMS || super::super::cloud_only(&meta) {
        return None;
    }
    let mut bytes = Vec::with_capacity(meta.len() as usize);
    file.take(MAX_SUMS).read_to_end(&mut bytes).ok()?;
    // PowerShell's `Out-File` writes UTF-16 with a byte order mark.
    if let Some(rest) = bytes.strip_prefix(&[0xFF, 0xFE]) {
        let units: Vec<u16> = rest.chunks_exact(2).map(|c| u16::from_le_bytes([c[0], c[1]])).collect();
        return Some(String::from_utf16_lossy(&units));
    }
    let bytes = bytes.strip_prefix(&[0xEF, 0xBB, 0xBF]).unwrap_or(&bytes);
    Some(String::from_utf8_lossy(bytes).into_owned())
}

/// True if `listed`, a name in a checksum file, names the program `name` (a path's last part,
/// case ignored as Windows does).
fn names(listed: &str, name: &str) -> bool {
    let last = listed.trim().rsplit(['/', '\\']).next().unwrap_or_default();
    last.eq_ignore_ascii_case(name)
}

/// The digest `text`, a checksum file, lists for the program `name`. Understands what
/// `sha256sum` writes (`<hex>  <name>`, `<hex> *<name>`), the BSD form
/// (`SHA256 (<name>) = <hex>`) and, when `own` (the file is `<name>.sha256` itself), a line
/// that is only the hex digits.
pub fn digest_in(text: &str, name: &str, own: bool) -> Option<[u8; 32]> {
    let mut lone = None;
    for line in text.lines().take(100_000) {
        let line = line.trim();
        if let Some(rest) = line.strip_prefix("SHA256 (").or_else(|| line.strip_prefix("SHA2-256 (")) {
            if let Some((file, hex)) = rest.rsplit_once(") =") {
                if names(file, name) {
                    if let Some(d) = from_hex(hex.trim()) {
                        return Some(d);
                    }
                }
            }
            continue;
        }
        let (hex, file) = line.split_once(char::is_whitespace).unwrap_or((line, ""));
        let Some(d) = from_hex(hex) else { continue };
        let file = file.trim_start().trim_start_matches('*');
        if file.is_empty() {
            lone = lone.or(Some(d));
        } else if names(file, name) {
            return Some(d);
        }
    }
    if own {
        lone
    } else {
        None
    }
}

#[cfg(test)]
mod sums_file_tests {
    use super::is_sums_file;

    #[test]
    fn checksum_files_for_a_program_by_name() {
        for yes in ["setup.exe.sha256", "SETUP.EXE.SHA256SUM", "setup.exe.sha256.txt", "SHA256SUMS", "sha256sums.txt", "checksums.txt"] {
            assert!(is_sums_file("setup.exe", yes), "{yes}");
        }
        for no in ["other.exe.sha256", "setup.exe", "passwords.txt", "SHA256SUMS.asc"] {
            assert!(!is_sums_file("setup.exe", no), "{no}");
        }
    }
}
