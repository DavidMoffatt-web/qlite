//! "Open in its default app" from a Preview's title bar. Platform-free: which files are
//! offered, and the message a Viewer sends the Helper to ask.
//!
//! A sandboxed Viewer can't start programs, so the Helper opens the file. A Viewer that a
//! harmful file has taken over could send that message too, so what the Helper may do is
//! narrow: open the one file it handed that Viewer, with that file type's default app, and
//! never a program or script (opening one runs it). This list keeps the button off such
//! files; the Helper checks again with Windows' own list of dangerous types.

use std::path::{Path, PathBuf};

/// Viewer -> Helper: open the file this Preview shows in its default app. The data is
/// [`request`]. Answered 1 if taken.
pub const OPEN_FILE: usize = 0x716c_6f66; // "qlof"

/// Types whose default action runs code, or hands the file to something that does. Lower
/// case, without the dot. Windows' `AssocIsDangerous` is asked as well, in the Helper.
const PROGRAMS: &[&str] = &[
    "exe", "com", "scr", "pif", "cpl", "msc", "msi", "msp", "mst", "appx", "msix", "appxbundle", "msixbundle", "appinstaller", "bat", "cmd",
    "ps1", "ps1xml", "ps2", "ps2xml", "psc1", "psc2", "psd1", "psm1", "vb", "vbe", "vbs", "js", "jse", "ws", "wsc", "wsf", "wsh", "hta", "jar", "lnk",
    "url", "website", "scf", "shb", "shs", "reg", "inf", "ins", "isp", "application", "appref-ms", "gadget", "settingcontent-ms", "msh", "msh1",
    "msh2", "mshxml", "msh1xml", "msh2xml", "chm", "hlp", "dll", "ocx", "sys", "drv", "library-ms", "search-ms", "searchconnector-ms",
    "diagcab", "xbap", "xll", "py", "pyw", "pyc", "pyo", "pl", "rb", "sh", "bash", "ade", "adp", "mde", "mdb", "accde", "grp", "crt", "der",
    "cer", "p7b", "pfx", "iqy", "slk", "theme", "themepack", "deskthemepack", "mof", "jnlp", "vhd", "vhdx", "iso", "img",
];

/// Whether the title bar offers Open for `path`: not a program or script (by name only:
/// nothing is read). A folder is offered: it opens in Explorer.
pub fn offered(path: &Path) -> bool {
    match path.extension().and_then(|e| e.to_str()) {
        Some(ext) => !PROGRAMS.contains(&ext.to_ascii_lowercase().as_str()),
        None => true,
    }
}

/// What an [`OPEN_FILE`] message asks for.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct OpenRequest {
    /// The Viewer's window: the Helper finds its process, and opens only what it handed it.
    pub hwnd: isize,
    pub path: PathBuf,
}

/// The data of an [`OPEN_FILE`] message: `hwnd|path`.
pub fn request(hwnd: isize, path: &Path) -> String {
    format!("{hwnd}|{}", path.display())
}

/// The request in an [`OPEN_FILE`] message, or `None`: malformed, a path not spelled like a
/// previewed file, or a type that isn't [`offered`]. Spelling only: nothing is opened here.
pub fn parse(data: &str) -> Option<OpenRequest> {
    let (hwnd, path) = data.split_once('|')?;
    let hwnd = hwnd.parse().ok().filter(|&h: &isize| h != 0)?;
    let path = crate::helper::intake::preview_path(path)?;
    offered(&path).then_some(OpenRequest { hwnd, path })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn documents_are_offered_and_programs_are_not() {
        for ok in [r"C:\a\report.pdf", r"C:\a\Deck.PPTX", r"C:\a\notes", r"\\fs01\share\photo.jpg"] {
            assert!(offered(Path::new(ok)), "{ok}");
        }
        for no in [r"C:\a\setup.exe", r"C:\a\run.CMD", r"C:\a\x.ps1", r"C:\a\link.lnk", r"C:\a\page.hta", r"C:\a\pkg.msi", r"C:\a\x.js"] {
            assert!(!offered(Path::new(no)), "{no}");
        }
    }

    #[test]
    fn a_request_round_trips_and_refuses_programs_and_odd_paths() {
        let data = request(1234, Path::new(r"C:\docs\a|b.pdf"));
        assert_eq!(parse(&data), Some(OpenRequest { hwnd: 1234, path: PathBuf::from(r"C:\docs\a|b.pdf") }));
        assert_eq!(parse(r"1234|C:\docs\setup.exe"), None);
        assert_eq!(parse(r"0|C:\docs\a.pdf"), None);
        assert_eq!(parse(r"1234|docs\a.pdf"), None);
        assert_eq!(parse(r"1234|\\?\C:\a.pdf"), None);
        assert_eq!(parse("1234"), None);
    }
}
