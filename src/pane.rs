// SPDX-License-Identifier: GPL-3.0-or-later
// qlite - minimal-RAM file previewer for Windows. Copyright (C) 2026 qlite contributors. See LICENSE.

//! Previews inside other programs' preview panes: classic Outlook's reading pane and Explorer's
//! preview pane (`[preview_pane] types`, off by default). qlite is a Windows preview handler:
//! Windows starts `qlite.exe --preview-pane .ext` when one of them asks for a preview; that
//! process gets the file as a read-only stream and shows it with an ordinary Viewer in the
//! AppContainer, placed in the pane.
//!
//! Windows keeps one handler per file type for every program that has such a pane, so there is
//! one switch for all of them. Each type has a class id of its own ([`clsid`]): a host names
//! no type with a stream, and the class says which it was.
//!
//! These are the decisions; `win::pane` holds the registry and COM side.

/// Which files qlite previews in other programs' preview panes.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Types {
    #[default]
    Off,
    /// Markdown only: a type Windows has no previewer for, to try the pane with.
    Markdown,
    /// Every type qlite reads.
    All,
}

pub const TYPES: [Types; 3] = [Types::Off, Types::Markdown, Types::All];

impl Types {
    pub fn name(self) -> &'static str {
        match self {
            Types::Off => "off",
            Types::Markdown => "markdown",
            Types::All => "all",
        }
    }

    pub fn from_name(name: &str) -> Option<Types> {
        TYPES.into_iter().find(|t| t.name() == name)
    }

    /// The extensions to register, without the dot, sorted.
    pub fn extensions(self) -> Vec<&'static str> {
        let mut all: Vec<&'static str> = match self {
            Types::Off => Vec::new(),
            Types::Markdown => vec!["md"],
            Types::All => crate::documents::formats().iter().filter(|f| !f.folders).flat_map(|f| f.extensions).copied().collect(),
        };
        all.sort_unstable();
        all.dedup();
        all
    }

    /// The extensions to register on Windows build `build`, whose own text previewer says
    /// (`declared`) that it may show downloaded files without asking. Where Explorer has no such
    /// exception it refuses every handler a downloaded file, but not a picture it shows without
    /// one, so those pictures stay with Windows.
    pub fn extensions_on(self, build: u32, declared: bool) -> Vec<&'static str> {
        let mut all = self.extensions();
        if build < SHOWS_DOWNLOADED || !declared {
            all.retain(|e| !SHOWN_BY_WINDOWS.contains(e));
        }
        all
    }
}

/// Whose preview pane it is. Each remembers how its previews open apart from the other and from
/// Space (`[explorer_pane]`, `[outlook_pane]`).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Host {
    /// Explorer, and any other program with such a pane (a file dialog, say).
    Explorer,
    Outlook,
}

pub const HOSTS: [Host; 2] = [Host::Explorer, Host::Outlook];

impl Host {
    pub fn name(self) -> &'static str {
        match self {
            Host::Explorer => "explorer",
            Host::Outlook => "outlook",
        }
    }

    pub fn from_name(name: &str) -> Option<Host> {
        HOSTS.into_iter().find(|h| h.name() == name)
    }

    /// The section of the settings file its choices are in.
    pub fn section(self) -> &'static str {
        match self {
            Host::Explorer => "explorer_pane",
            Host::Outlook => "outlook_pane",
        }
    }

    /// The program whose window the pane is in, by its exe.
    pub fn of_program(exe: &str) -> Host {
        let name = exe.rsplit(['/', '\\']).next().unwrap_or("");
        if name.eq_ignore_ascii_case("outlook.exe") { Host::Outlook } else { Host::Explorer }
    }
}

/// What the preview handler may ask the Helper to do with the window of a Viewer started for it.
/// Before Windows 11, Windows refuses a handler at low integrity (Explorer's) these calls on a
/// window of the AppContainer: access denied on Server 2022, build 20348, 2026-12-23.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum WindowAct {
    /// Put it in the handler's frame, this wide and high.
    Place(i32, i32),
    /// Resize it there.
    Size(i32, i32),
    /// Pass on a message the frame got: one of [`PASSED_ON`].
    Pass { msg: u32, wparam: usize, lparam: isize },
}

/// The mouse and key messages a frame passes on, and WM_CLOSE. The Helper posts nothing else,
/// and to no window but that of the Viewer it started for the handler that asks.
pub const PASSED_ON: [u32; 13] = [
    0x0010, // WM_CLOSE
    0x0100, // WM_KEYDOWN
    0x0200, // WM_MOUSEMOVE
    0x0201, 0x0202, 0x0203, // WM_LBUTTONDOWN, UP, DBLCLK
    0x0205, // WM_RBUTTONUP
    0x0207, 0x0208, // WM_MBUTTONDOWN, UP
    0x020A, 0x020E, // WM_MOUSEWHEEL, WM_MOUSEHWHEEL
    0x0215, // WM_CAPTURECHANGED
    0x02A3, // WM_MOUSELEAVE
];

/// A handler's request about the Viewer's `window` and its own `frame` (window handles, which
/// have 32 bits that count).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct WindowRequest {
    pub window: u32,
    pub frame: u32,
    pub act: WindowAct,
}

impl WindowRequest {
    pub fn encode(&self) -> String {
        let (a, b, c, d) = match self.act {
            WindowAct::Place(w, h) => ("place", w as isize, h as usize, 0),
            WindowAct::Size(w, h) => ("size", w as isize, h as usize, 0),
            WindowAct::Pass { msg, wparam, lparam } => ("pass", msg as isize, wparam, lparam),
        };
        format!("{}|{}|{a}|{b}|{c}|{d}", self.window, self.frame)
    }

    /// The request in `data`, or None. Whose windows they are is the broker's check.
    pub fn decode(data: &str) -> Option<Self> {
        let parts: Vec<&str> = data.split('|').collect();
        let [window, frame, act, a, b, c] = parts[..] else { return None };
        let (window, frame) = (window.parse().ok()?, frame.parse().ok()?);
        let size = || {
            let side = |t: &str| t.parse::<i32>().ok().filter(|n| (1..=32767).contains(n));
            Some((side(a)?, side(b)?))
        };
        let act = match act {
            "place" => size().map(|(w, h)| WindowAct::Place(w, h))?,
            "size" => size().map(|(w, h)| WindowAct::Size(w, h))?,
            "pass" => {
                let msg = a.parse().ok().filter(|m| PASSED_ON.contains(m))?;
                WindowAct::Pass { msg, wparam: b.parse().ok()?, lparam: c.parse().ok()? }
            }
            _ => return None,
        };
        (window != 0 && frame != 0).then_some(WindowRequest { window, frame, act })
    }
}

/// Of the types `want`ed, those qlite may take over. Classic Outlook uses only a previewer that
/// an administrator has set up for the whole computer (`set_up`), and one previewer serves both
/// programs: taking over a type that isn't set up would leave Outlook with none.
pub fn allowed(mut want: Vec<&'static str>, classic_outlook: bool, set_up: impl Fn(&str) -> bool) -> Vec<&'static str> {
    if classic_outlook {
        want.retain(|e| set_up(e));
    }
    want
}

/// The first Windows build (Windows 11 24H2) the exception was seen on; Windows Server 2022
/// (20348) refuses.
const SHOWS_DOWNLOADED: u32 = 26100;

/// The pictures Windows shows in a preview pane with no preview handler.
const SHOWN_BY_WINDOWS: [&str; 11] = ["bmp", "dib", "gif", "ico", "jfif", "jpe", "jpeg", "jpg", "png", "tif", "tiff"];

/// The first half of every class id of [`clsid`].
const FIRST: u128 = 0x7b1d_53c2_90e4_4d6a;

/// The class id of the handler for `ext`: a fixed first half, and a hash (FNV-1a) of the
/// extension.
pub fn clsid(ext: &str) -> u128 {
    let hash = ext.bytes().fold(0xcbf2_9ce4_8422_2325u64, |h, b| (h ^ u64::from(b.to_ascii_lowercase())).wrapping_mul(0x0000_0100_0000_01b3));
    (FIRST << 64) | u128::from(hash)
}

/// Whether `class`, as the registry writes it, is one of [`clsid`]'s.
pub fn is_ours(class: &str) -> bool {
    let start = braced(FIRST << 64);
    class.get(..20).is_some_and(|c| c.eq_ignore_ascii_case(&start[..20]))
}

/// A class id as the registry writes it: `{8-4-4-4-12}`.
pub fn braced(id: u128) -> String {
    let h = format!("{id:032X}");
    format!("{{{}-{}-{}-{}-{}}}", &h[..8], &h[8..12], &h[12..16], &h[16..20], &h[20..])
}

/// Whether `ext` can be a file extension in a command line or registry key: what Windows hands
/// back to `--preview-pane`.
pub fn is_extension(ext: &str) -> bool {
    !ext.is_empty() && ext.len() <= 16 && ext.bytes().all(|b| b.is_ascii_alphanumeric() || matches!(b, b'_' | b'-' | b'+'))
}

/// The type of an attachment called `name`, from the class for `ext`. Types that open in one
/// program can share a handler, so the name's own extension goes first where qlite reads it.
pub fn type_of(name: Option<&str>, ext: &str) -> String {
    let own = name.and_then(|n| n.rsplit_once('.')).map(|(_, e)| e.to_ascii_lowercase());
    own.filter(|e| Types::All.extensions().contains(&e.as_str())).unwrap_or_else(|| ext.to_string())
}

/// The name for the copy of an attachment: the name the stream gives, if any, without folders
/// or characters a file name can't hold, and always ending in `ext` (the type Windows chose the
/// handler by).
pub fn copy_name(given: Option<&str>, ext: &str) -> String {
    let name = given.unwrap_or("").rsplit(['/', '\\']).next().unwrap_or("");
    let clean: String = name.chars().filter(|c| !c.is_control() && !r#"<>:"/\|?*"#.contains(*c)).collect();
    let stem = match clean.rsplit_once('.') {
        Some((stem, e)) if e.eq_ignore_ascii_case(ext) => stem,
        _ => &clean,
    };
    let stem: String = stem.trim_matches([' ', '.']).chars().take(80).collect();
    format!("{}.{ext}", if stem.is_empty() { "attachment" } else { &stem })
}

/// How the names of the copies begin.
pub const COPY_PREFIX: &str = "qlite-pane-";

/// Whether `path` is named like a copy made for a pane.
pub fn is_copy_name(path: &std::path::Path) -> bool {
    path.file_name().is_some_and(|n| n.to_string_lossy().starts_with(COPY_PREFIX))
}

/// The file name of `path` as the user knows it: a copy made for a pane
/// (`qlite-pane-<process>-<number>-<name>`) by the name of the original.
pub fn shown_name(path: &std::path::Path) -> String {
    let name = path.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
    let number = |s: &str| !s.is_empty() && s.bytes().all(|b| b.is_ascii_digit());
    let mut parts = name.strip_prefix(COPY_PREFIX).unwrap_or("").splitn(3, '-');
    match (parts.next(), parts.next(), parts.next()) {
        (Some(process), Some(n), Some(original)) if number(process) && number(n) && !original.is_empty() => original.to_string(),
        _ => name,
    }
}

/// What was at a registry value before qlite wrote it, so turning the pane off puts it back.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Before {
    /// How many of the key's path parts were there.
    pub parts: usize,
    /// The value it had, if it had one.
    pub value: Option<String>,
}

impl Before {
    pub fn encode(&self) -> String {
        match &self.value {
            Some(v) => format!("{}={v}", self.parts),
            None => self.parts.to_string(),
        }
    }

    pub fn decode(text: &str) -> Option<Before> {
        let (parts, value) = match text.split_once('=') {
            Some((p, v)) => (p, Some(v.to_string())),
            None => (text, None),
        };
        Some(Before { parts: parts.parse().ok()?, value })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn window_requests_come_back_as_sent_and_others_are_refused() {
        let acts = [WindowAct::Place(400, 300), WindowAct::Size(1, 32767), WindowAct::Pass { msg: 0x020A, wparam: usize::MAX, lparam: -7 }];
        for act in acts {
            let r = WindowRequest { window: 70000, frame: u32::MAX, act };
            assert_eq!(WindowRequest::decode(&r.encode()), Some(r));
        }
        // WM_COPYDATA, WM_SYSCOMMAND, WM_COMMAND, WM_CHAR, WM_SETTEXT.
        for msg in [0x4A, 0x112, 0x111, 0x102, 0x0C] {
            assert_eq!(WindowRequest::decode(&format!("1|2|pass|{msg}|0|0")), None);
        }
        for bad in ["", "1|2|place|0|5|0", "1|2|size|5|40000|0", "0|2|place|5|5|0", "1|0|place|5|5|0", "1|2|hide|5|5|0", "1|2|place|5|5", "1|2|place|5|5|0|0", "-1|2|place|5|5|0"] {
            assert_eq!(WindowRequest::decode(bad), None, "{bad}");
        }
    }

    #[test]
    fn every_extension_has_a_class_id_of_its_own() {
        let all = Types::All.extensions();
        assert!(all.len() > 50, "{all:?}");
        for ext in ["docx", "xlsx", "txt", "md"] {
            assert!(all.contains(&ext), "{ext}");
        }
        assert!(all.iter().all(|e| is_extension(e)), "{all:?}");
        let mut ids: Vec<u128> = all.iter().map(|e| clsid(e)).collect();
        ids.sort_unstable();
        ids.dedup();
        assert_eq!(ids.len(), all.len());
        assert_eq!(Types::Markdown.extensions(), ["md"]);
        assert!(Types::Off.extensions().is_empty());
    }

    #[test]
    fn pictures_stay_with_a_windows_that_refuses_downloaded_files() {
        assert_eq!(Types::All.extensions_on(26100, true), Types::All.extensions());
        for (build, declared) in [(20348, true), (20348, false), (26100, false)] {
            let some = Types::All.extensions_on(build, declared);
            assert!(!some.contains(&"jpg") && !some.contains(&"png"), "{build} {declared}");
            assert!(some.contains(&"zip") && some.contains(&"docx") && some.contains(&"svg"), "{build} {declared}");
        }
        assert_eq!(Types::Markdown.extensions_on(20348, false), ["md"]);
    }

    #[test]
    fn outlook_keeps_its_previewers_until_qlite_is_set_up_for_it() {
        let want = Types::All.extensions();
        assert_eq!(allowed(want.clone(), false, |_| false), want);
        assert!(allowed(want.clone(), true, |_| false).is_empty());
        assert_eq!(allowed(want, true, |e| e == "zip"), ["zip"]);
    }

    #[test]
    fn the_program_says_whose_pane_it_is() {
        assert_eq!(Host::of_program(r"C:\Program Files\Microsoft Office\root\Office16\OUTLOOK.EXE"), Host::Outlook);
        assert_eq!(Host::of_program(r"C:\Windows\explorer.exe"), Host::Explorer);
        assert_eq!(Host::of_program(""), Host::Explorer);
        for h in HOSTS {
            assert_eq!(Host::from_name(h.name()), Some(h));
        }
    }

    #[test]
    fn a_class_id_is_written_as_windows_does() {
        assert_eq!(braced(0x8895b1c6_b41f_4c1c_a562_0d564250836f), "{8895B1C6-B41F-4C1C-A562-0D564250836F}");
    }

    #[test]
    fn its_own_class_ids_are_known_from_others() {
        assert!(is_ours(&braced(clsid("md"))) && is_ours(&braced(clsid("pdf")).to_lowercase()));
        assert!(!is_ours("{8895B1C6-B41F-4C1C-A562-0D564250836F}") && !is_ours("") && !is_ours("{7B1D53C2"));
    }

    #[test]
    fn the_name_says_the_type_where_a_handler_is_shared() {
        assert_eq!(type_of(Some("a.LOG"), "txt"), "log");
        assert_eq!(type_of(Some("a.exe.unknownthing"), "txt"), "txt");
        assert_eq!(type_of(None, "txt"), "txt");
    }

    #[test]
    fn a_copy_is_named_after_the_attachment_and_keeps_the_type() {
        assert_eq!(copy_name(Some("Q3 report.PDF"), "pdf"), "Q3 report.pdf");
        assert_eq!(copy_name(Some(r"..\..\x\a.md"), "md"), "a.md");
        assert_eq!(copy_name(Some("a.exe"), "md"), "a.exe.md");
        assert_eq!(copy_name(Some("a:b|c.md"), "md"), "abc.md");
        assert_eq!(copy_name(Some(" ... "), "md"), "attachment.md");
        assert_eq!(copy_name(None, "md"), "attachment.md");
    }

    #[test]
    fn windows_can_start_the_handler_and_the_handler_a_viewer() {
        use crate::cli::{pane_viewer_args, parse, Role};
        let role = parse(["--preview-pane", ".md", "-Embedding"].map(String::from).to_vec());
        assert_eq!(role, Role::PreviewPane(".md".into()));
        let args = pane_viewer_args(std::path::Path::new("--x.md"), Host::Outlook, false).into_iter().map(|a| a.into_string().unwrap()).collect();
        let Role::Viewer(v) = parse(args) else { panic!("not a Viewer") };
        assert!(v.pane == Some(Host::Outlook) && v.from_helper && v.file.to_str() == Some("--x.md"));
    }

    #[test]
    fn a_copy_is_shown_by_its_own_name() {
        let shown = |n: &str| shown_name(std::path::Path::new(n));
        assert_eq!(shown("/t/qlite-pane-57296-2-corrupt-1.docx"), "corrupt-1.docx");
        assert_eq!(shown("/t/a.docx"), "a.docx");
        let from_internet = |n: &str| crate::documents::linked::from_internet(std::path::Path::new(n));
        assert!(from_internet("/t/qlite-pane-57296-2-a.md") && !from_internet("/t/a.md"));
        assert_eq!(shown("/t/qlite-pane-x-2-a.md"), "qlite-pane-x-2-a.md");
        assert_eq!(shown("/t/qlite-pane-1-2-"), "qlite-pane-1-2-");
    }

    #[test]
    fn what_was_there_survives_a_round_trip() {
        for b in [Before { parts: 3, value: None }, Before { parts: 5, value: Some("{A}=b".into()) }, Before { parts: 5, value: Some(String::new()) }] {
            assert_eq!(Before::decode(&b.encode()), Some(b));
        }
        assert_eq!(Before::decode("x"), None);
    }
}
