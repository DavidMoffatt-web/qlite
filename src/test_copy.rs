// SPDX-License-Identifier: GPL-3.0-or-later
// qlite - minimal-RAM file previewer for Windows. Copyright (C) 2026 qlite contributors. See LICENSE.

//! The test copy of a shared install: a second copy of qlite beside the main one (the main
//! copy's folder name with `-test` added, such as `C:\Program Files\qlite-test`), which the
//! administrator keeps on beta or test builds for the users listed in the administrator's
//! file:
//!
//! ```toml
//! [admin]
//! test_users = ["alice", "CONTOSO\\bob"]   # these users run the test copy
//! test_channel = "beta"                    # what "Update test copy" installs: beta or test
//! ```
//!
//! Every user starts the main copy (from its startup entry or Start menu); a listed user's
//! Helper hands over to the test copy, and a test copy's Helper whose user is no longer listed
//! hands back. These are the decisions; the Windows side does the starting.

use crate::cut::Cut;
use std::path::{Path, PathBuf};

use crate::{settings::Seen, update::Channel};

/// What the test copy's folder name adds to the main copy's.
pub const SUFFIX: &str = "-test";

/// `dir` without [`SUFFIX`], if its name ends in it.
fn stripped(dir: &Path) -> Option<PathBuf> {
    let name = dir.file_name()?.to_string_lossy().into_owned();
    let cut = name.len().checked_sub(SUFFIX.len())?;
    (cut > 0 && name.is_char_boundary(cut) && name.cut(cut..).eq_ignore_ascii_case(SUFFIX)).then(|| dir.with_file_name(name.cut(..cut)))
}

/// Whether `dir` is a test copy's folder: its name is a main copy's (one with a qlite.exe, as
/// `has_exe` says) with [`SUFFIX`] added. A folder that only happens to end in `-test` isn't.
pub fn is_test(dir: &Path, has_exe: impl Fn(&Path) -> bool) -> bool {
    stripped(dir).is_some_and(|main| has_exe(&main))
}

/// The main copy's folder, from either copy's folder.
pub fn main_of(dir: &Path, has_exe: impl Fn(&Path) -> bool) -> PathBuf {
    match stripped(dir) {
        Some(main) if has_exe(&main) => main,
        _ => dir.to_path_buf(),
    }
}

/// The test copy's folder (there or not), from either copy's folder.
pub fn test_of(dir: &Path, has_exe: impl Fn(&Path) -> bool) -> PathBuf {
    let main = main_of(dir, has_exe);
    let name = main.file_name().map_or_else(|| "qlite".to_string(), |n| n.to_string_lossy().into_owned());
    main.with_file_name(format!("{name}{SUFFIX}"))
}

/// Whether `dir` holds a qlite.exe: the usual `has_exe` for the functions above.
pub fn has_exe(dir: &Path) -> bool {
    dir.join("qlite.exe").is_file()
}

/// Whether a folder, as seen once open, is one only administrators can change: a real folder
/// (not a link) owned by an administrator, which the user's everyday rights can't add files to
/// (`closed` says so; None when that couldn't be told, which doesn't count).
pub fn locked_down(seen: &Seen, closed: Option<bool>) -> bool {
    seen.trusted() && closed == Some(true)
}

/// Whether the signed-in user (`user` in `domain`) is on the list: an entry with a backslash
/// names the domain too, one without matches the user in any domain. Letter case doesn't count.
pub fn listed(users: &[String], domain: &str, user: &str) -> bool {
    let full = format!("{domain}\\{user}");
    users.iter().map(|u| u.trim()).any(|u| if u.contains('\\') { u.eq_ignore_ascii_case(&full) } else { u.eq_ignore_ascii_case(user) })
}

/// Where a Helper running from `dir` should be: the other copy's folder when it should move,
/// None to stay. A listed user moves to the test copy if it has a qlite.exe; anyone else on a
/// test copy moves back to the main copy if that has one.
pub fn move_to(dir: &Path, listed: bool, has_exe: impl Fn(&Path) -> bool) -> Option<PathBuf> {
    let target = match (is_test(dir, &has_exe), listed) {
        (false, true) => test_of(dir, &has_exe),
        (true, false) => main_of(dir, &has_exe),
        _ => return None,
    };
    has_exe(&target).then_some(target)
}

/// The users `test_users` under `[admin]` in the administrator's file `admin` lists.
pub fn users(admin: &str) -> Vec<String> {
    crate::settings::admin_list(admin, "test_users")
}

/// The channel `test_channel` under `[admin]` names; Beta when it is missing or stable (a
/// test copy on stable releases would be the main copy again).
pub fn channel(admin: &str) -> Channel {
    crate::settings::admin_list(admin, "test_channel")
        .first()
        .and_then(|c| Channel::from_name(c))
        .filter(|c| *c != Channel::Stable)
        .unwrap_or(Channel::Beta)
}

/// The value `test_users` is written with.
pub fn users_value(users: &[String]) -> String {
    let quoted: Vec<String> = users.iter().map(|u| format!("\"{}\"", u.trim().replace('\\', "\\\\").replace('"', ""))).collect();
    format!("[{}]", quoted.join(", "))
}

/// The names typed in a box, split at commas, semicolons and line ends, blanks dropped.
pub fn parse_names(text: &str) -> Vec<String> {
    let mut out: Vec<String> = Vec::new();
    for name in text.split([',', ';', '\n', '\r']).map(str::trim).filter(|n| !n.is_empty()) {
        if !out.iter().any(|o| o.eq_ignore_ascii_case(name)) {
            out.push(name.to_string());
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    const ADMINS: &str = "S-1-5-32-544";

    fn seen(owner: Option<&str>, reparse: bool) -> Seen<'_> {
        Seen { owner, reparse, links: 1 }
    }

    #[test]
    fn locked_down_needs_admin_owner_real_folder_and_closed_to_users() {
        assert!(locked_down(&seen(Some(ADMINS), false), Some(true)));
        assert!(locked_down(&seen(Some("S-1-5-18"), false), Some(true)));
        // A user's folder, one users can add to, a link, or an unknown answer is refused.
        assert!(!locked_down(&seen(Some("S-1-5-21-1-2-3-1001"), false), Some(true)));
        assert!(!locked_down(&seen(Some(ADMINS), false), Some(false)));
        assert!(!locked_down(&seen(Some(ADMINS), true), Some(true)));
        assert!(!locked_down(&seen(Some(ADMINS), false), None));
        assert!(!locked_down(&seen(None, false), Some(true)));
    }
}
