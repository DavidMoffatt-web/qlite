//! The strip along the bottom of a preview whose file links to pictures on another computer
//! that weren't opened ([`super::linked`]). It names the computers and why, and offers to load
//! them for this file only, after a second click on a plain warning. For a file with a Mark of
//! the Web from the Internet (downloaded, or saved from an email) it only says why: that is the
//! file Microsoft turned the preview pane off for. Hide puts it away for this file.
//!
//! The strip wraps the document: the document gets the window less the strip, and every call
//! outside the strip goes to it unchanged.

use std::{
    path::Path,
    sync::Arc,
};

use super::{
    file_access::Allow,
    linked::{self, Check, Trusted},
    media::PlayKey,
    theme, Align, Color, Document, Frame, Item, Measure, OpenContext, Rect, Selectable, Size, TextStyle, Viewport,
};

/// Opens a file with its links judged by the given [`Check`].
pub type OpenChecked = fn(&Path, &OpenContext, Arc<Check>) -> Result<Box<dyn Document>, String>;

/// Opens the document again with these servers loaded too (a Viewer in an AppContainer asks
/// the Helper first, which asks the user: see `file_access::allow_servers`).
pub type Reopen = Box<dyn FnMut(&[String]) -> Result<Reopened, String>>;

/// What a [`Reopen`] did.
pub enum Reopened {
    /// The document again, and the servers its links still skip.
    Loaded(Box<dyn Document>, Vec<String>),
    /// The user said no where they were asked again.
    Refused,
    /// The user is being asked, under this number; [`Document::servers_answered`] says when
    /// they have answered.
    Asking(u32),
}

// Metrics at 96 dpi (the strip does not zoom with the content).
const H: i32 = 52;
const PAD: i32 = 10;
const FONT: i32 = 12;
const BUTTON_H: i32 = 24;
const BUTTON_PAD: i32 = 12;
const GAP: i32 = 8;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum State {
    /// Says what was skipped, with Load (unless from the Internet) and Hide.
    Note,
    /// The warning, with Load anyway and Cancel.
    Asking,
    /// The Helper is asking the user this question (by number), in a window of its own.
    Waiting(u32),
    Hidden,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Button {
    Load,
    LoadAnyway,
    Cancel,
    Hide,
}

pub struct LinkStrip {
    inner: Box<dyn Document>,
    servers: Vec<String>,
    allowed: Vec<String>,
    from_internet: bool,
    reopen: Reopen,
    state: State,
    /// Why loading failed, shown in the note.
    failed: Option<String>,
    /// Where the buttons were drawn, for clicks.
    buttons: Vec<(Rect, Button)>,
}

/// Opens a document whose file links to others by path, through `open` with a [`Check`] for
/// its folder, and adds the strip if any link named a computer that wasn't opened. Files with no
/// such links cost nothing more: the Mark of the Web is read only when there is a strip.
pub fn open(path: &Path, ctx: &OpenContext, open: OpenChecked) -> Result<Box<dyn Document>, String> {
    let servers = ctx.trusted_servers.clone();
    let links = Arc::new(Check::for_file(path, Trusted { servers: servers.clone(), this_file: Vec::new() }));
    let doc = open(path, ctx, links.clone())?;
    let skipped = links.skipped();
    if skipped.is_empty() {
        return Ok(doc);
    }
    let (file, host, show_all) = (path.to_path_buf(), ctx.host, ctx.show_all);
    let reopen: Reopen = Box::new(move |allowed| {
        match super::file_access::allow_servers(&file, allowed) {
            Allow::Yes => {}
            Allow::No => return Ok(Reopened::Refused),
            Allow::Asking(ask) => return Ok(Reopened::Asking(ask)),
        }
        // Copied rather than mapped: the first document still holds the file.
        let ctx = OpenContext { copy_files: true, trusted_servers: servers.clone(), host, show_all, ..OpenContext::default() };
        let links = Arc::new(Check::for_file(&file, Trusted { servers: servers.clone(), this_file: allowed.to_vec() }));
        let doc = open(&file, &ctx, links.clone())?;
        Ok(Reopened::Loaded(doc, links.skipped()))
    });
    Ok(wrap(doc, skipped, linked::from_internet(path), reopen))
}

/// `inner`, with the strip when `servers` (as `\\host`) is not empty.
pub fn wrap(inner: Box<dyn Document>, servers: Vec<String>, from_internet: bool, reopen: Reopen) -> Box<dyn Document> {
    if servers.is_empty() {
        return inner;
    }
    Box::new(LinkStrip { inner, servers, allowed: Vec::new(), from_internet, reopen, state: State::Note, buttons: Vec::new(), failed: None })
}

/// The most characters of a computer's name the strip shows.
const NAME_MAX: usize = 40;

/// `name`, or the end of it after `…` when it is long: the end is the domain that says whose
/// computer it is.
fn short(name: &str) -> String {
    let n = name.chars().count();
    if n <= NAME_MAX {
        return name.to_string();
    }
    let tail: String = name.chars().skip(n - (NAME_MAX - 1)).collect();
    format!("…{tail}")
}

impl LinkStrip {
    fn showing(&self) -> bool {
        self.state != State::Hidden && !self.servers.is_empty()
    }

    /// The strip's height in `vp`, 0 when there is none or the window is too small for it.
    fn height(&self, vp: &Viewport) -> i32 {
        let h = vp.zoomed(1.0).px(H);
        if self.showing() && !vp.text_only && vp.height > 3 * h {
            h
        } else {
            0
        }
    }

    /// `vp` less the strip.
    fn above(&self, vp: &Viewport) -> Viewport {
        Viewport { height: vp.height - self.height(vp), ..*vp }
    }

    fn names(&self) -> String {
        match self.servers.as_slice() {
            [one] => short(one),
            [a, b] => format!("{} and {}", short(a), short(b)),
            [first, rest @ ..] => format!("{} and {} more", short(first), rest.len()),
            [] => String::new(),
        }
    }

    fn lines(&self) -> (String, String) {
        let names = self.names();
        match self.state {
            State::Asking => (
                format!("Load only if you trust {names} and whoever sent you this file."),
                "Windows will sign in to that computer as you, handing it your Windows sign-in.".to_string(),
            ),
            State::Waiting(_) => (
                format!("Answer qlite's question to load the pictures on {names}"),
                "It asks in a window of its own.".to_string(),
            ),
            _ if self.failed.is_some() => (format!("Pictures on {names} couldn't be loaded"), self.failed.clone().unwrap_or_default()),
            _ if self.from_internet => (
                format!("Pictures on {names} weren't loaded"),
                "This file came from the Internet. Opening them would send your Windows sign-in to that computer.".to_string(),
            ),
            _ => (
                format!("Pictures on {names} weren't loaded"),
                "Opening them sends your Windows sign-in to that computer.".to_string(),
            ),
        }
    }

    fn button_set(&self) -> &'static [(Button, &'static str)] {
        match self.state {
            State::Asking => &[(Button::LoadAnyway, "Load anyway"), (Button::Cancel, "Cancel")],
            State::Waiting(_) => &[(Button::Hide, "Hide")],
            _ if self.from_internet || self.failed.is_some() => &[(Button::Hide, "Hide")],
            _ => &[(Button::Load, "Load pictures"), (Button::Hide, "Hide")],
        }
    }

    fn draw(&mut self, f: &mut Frame, vp: &Viewport, m: &dyn Measure) {
        self.buttons.clear();
        let h = self.height(vp);
        if h == 0 {
            return;
        }
        let ui = vp.zoomed(1.0);
        let pal = theme::palette();
        let (bg, edge, ink, soft) = if pal.dark {
            (Color::hex(0x3A2E12), Color::hex(0x8A6A1E), Color::hex(0xF2F2F2), Color::hex(0xC8C0B0))
        } else {
            (Color::hex(0xFFF4CE), Color::hex(0xE0C060), Color::hex(0x1A1A1A), Color::hex(0x5A5040))
        };
        let top = vp.height - h;
        f.fill(Rect::new(0, top, vp.width, h), bg);
        f.fill(Rect::new(0, top, vp.width, ui.px(1)), edge);
        let (pad, gap) = (ui.px(PAD), ui.px(GAP));

        // Buttons from the right.
        let style = TextStyle { align: Align::Center, ..TextStyle::sized(ui.px(FONT)) };
        let bh = ui.px(BUTTON_H);
        let by = top + (h - bh) / 2;
        let mut right = vp.width - pad;
        for &(button, label) in self.button_set().iter().rev() {
            let bw = m.text_width(label, &style) + 2 * ui.px(BUTTON_PAD);
            let r = Rect::new(right - bw, by, bw, bh);
            let primary = matches!(button, Button::Load | Button::LoadAnyway);
            let (fill, text) = if primary { (Color::hex(0x0067C0), Color::WHITE) } else { (pal.paper, ink) };
            f.fill(Rect::new(r.x - ui.px(1), r.y - ui.px(1), r.w + 2 * ui.px(1), r.h + 2 * ui.px(1)), edge);
            f.fill(r, fill);
            let tp = ((bh - m.line_height(&style)) / 2).max(0);
            f.text(Rect::new(r.x, r.y + tp, r.w, r.h - tp), label, style.colored(text));
            self.buttons.push((r, button));
            right = r.x - gap;
        }

        // Two lines of text on the left.
        let (first, second) = self.lines();
        let bold = TextStyle { bold: true, ..TextStyle::sized(ui.px(FONT)) }.colored(ink);
        let plain = TextStyle::sized(ui.px(FONT)).colored(soft);
        let lh = m.line_height(&plain);
        let w = (right - pad).max(0);
        let y = top + ((h - 2 * lh) / 2).max(0);
        f.text(Rect::new(pad, y, w, lh), first, bold);
        f.text(Rect::new(pad, y + lh, w, lh), second, plain);
    }

    fn press(&mut self, button: Button) {
        match button {
            // Where the file access asks the user itself (a contained Viewer's Helper, in a
            // window of its own: a Viewer there could draw any answer it liked in this strip).
            Button::Load if super::file_access::asks_user() => self.load(),
            Button::Load => self.state = State::Asking,
            Button::Cancel => self.state = State::Note,
            Button::Hide => self.state = State::Hidden,
            Button::LoadAnyway => self.load(),
        }
    }

    fn load(&mut self) {
        let mut allowed = self.allowed.clone();
        allowed.extend(self.servers.iter().cloned());
        self.state = State::Note;
        match (self.reopen)(&allowed) {
            Ok(Reopened::Loaded(doc, still)) => {
                self.inner = doc;
                self.allowed = allowed;
                self.servers = still;
            }
            Ok(Reopened::Refused) => {}
            Ok(Reopened::Asking(ask)) => self.state = State::Waiting(ask),
            Err(why) => self.failed = Some(why),
        }
    }

    fn button_at(&self, x: i32, y: i32) -> Option<Button> {
        self.buttons.iter().find(|(r, _)| x >= r.x && x < r.right() && y >= r.y && y < r.bottom()).map(|(_, b)| *b)
    }
}

impl Document for LinkStrip {
    fn kind(&self) -> &'static str {
        self.inner.kind()
    }

    fn view(&mut self, vp: &Viewport, m: &dyn Measure) -> Frame {
        let h = self.height(vp);
        let mut f = self.inner.view(&self.above(vp), m);
        if h > 0 {
            // The last of the content can still be scrolled up from under the strip.
            if f.extent.height > vp.height - h {
                f.extent = Size { width: f.extent.width, height: f.extent.height + h };
            }
            // Nothing of the document is drawn under the strip.
            f.items.retain(|i| !matches!(i, Item::Text { rect, .. } if rect.y >= vp.height - h));
            self.draw(&mut f, vp, m);
        } else {
            self.buttons.clear();
        }
        f
    }

    fn tabs(&self) -> Vec<String> {
        self.inner.tabs()
    }

    fn active_tab(&self) -> usize {
        self.inner.active_tab()
    }

    fn select_tab(&mut self, index: usize) -> bool {
        self.inner.select_tab(index)
    }

    fn click(&mut self, vp: &Viewport, m: &dyn Measure, x: i32, y: i32) -> Option<Viewport> {
        self.click_with(vp, m, x, y, false, false)
    }

    fn click_with(&mut self, vp: &Viewport, m: &dyn Measure, x: i32, y: i32, ctrl: bool, shift: bool) -> Option<Viewport> {
        let h = self.height(vp);
        if h > 0 && y >= vp.height - h {
            let button = self.button_at(x, y)?;
            self.press(button);
            return Some(*vp);
        }
        self.inner.click_with(&self.above(vp), m, x, y, ctrl, shift).map(|v| Viewport { height: vp.height, ..v })
    }

    fn clickable_at(&mut self, vp: &Viewport, m: &dyn Measure, x: i32, y: i32) -> bool {
        let h = self.height(vp);
        if h > 0 && y >= vp.height - h {
            return self.button_at(x, y).is_some();
        }
        self.inner.clickable_at(&self.above(vp), m, x, y)
    }

    fn selectable(&mut self) -> Selectable<'_> {
        self.inner.selectable()
    }

    fn busy(&self) -> bool {
        self.inner.busy()
    }

    fn capped(&self) -> bool {
        self.inner.capped()
    }

    fn show_all(&self) -> Option<crate::documents::show_all::AllCost> {
        self.inner.show_all()
    }

    fn view_key(&self) -> Option<&'static str> {
        self.inner.view_key()
    }

    fn stop_before_exit(&self) -> bool {
        self.inner.stop_before_exit()
    }

    fn page_at(&self, vp: &Viewport) -> Option<usize> {
        self.inner.page_at(&self.above(vp))
    }

    fn page_scroll(&self, vp: &Viewport, page: usize) -> Option<i32> {
        self.inner.page_scroll(&self.above(vp), page)
    }

    fn media_key(&mut self, key: PlayKey) -> bool {
        self.inner.media_key(key)
    }

    fn drag(&mut self, vp: &Viewport, x: i32, y: i32) -> bool {
        let above = self.above(vp);
        self.inner.drag(&above, x, y)
    }

    fn take_volume(&mut self) -> Option<u8> {
        self.inner.take_volume()
    }

    fn repaint_after(&self) -> Option<u32> {
        self.inner.repaint_after()
    }

    fn servers_answered(&mut self, ask: u32, yes: bool) -> bool {
        if self.state != State::Waiting(ask) {
            return self.inner.servers_answered(ask, yes);
        }
        if yes {
            // Asked again: the Helper kept the yes, so this answer comes at once.
            self.load();
        } else {
            self.state = State::Note;
        }
        true
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::documents::{FixedMeasure, Steps};
    use std::{cell::RefCell, rc::Rc};

    /// A document that draws one line of text and counts clicks.
    struct Plain(Rc<RefCell<u32>>, &'static str);

    impl Document for Plain {
        fn kind(&self) -> &'static str {
            "plain"
        }
        fn view(&mut self, vp: &Viewport, _m: &dyn Measure) -> Frame {
            let mut f = Frame::new(Color::WHITE, Size { width: vp.width, height: vp.height }, Steps::for_viewport(vp));
            f.text(Rect::new(0, 0, 100, 20), self.1, TextStyle::default());
            f
        }
        fn click(&mut self, vp: &Viewport, _m: &dyn Measure, _x: i32, _y: i32) -> Option<Viewport> {
            *self.0.borrow_mut() += 1;
            Some(*vp)
        }
    }

    type Asked = Rc<RefCell<Vec<Vec<String>>>>;

    fn strip(from_internet: bool) -> (Box<dyn Document>, Asked, Rc<RefCell<u32>>) {
        let clicks = Rc::new(RefCell::new(0));
        let asked = Rc::new(RefCell::new(Vec::new()));
        let seen = asked.clone();
        let reopen: Reopen = Box::new(move |allowed| {
            seen.borrow_mut().push(allowed.to_vec());
            Ok(Reopened::Loaded(Box::new(Plain(Rc::new(RefCell::new(0)), "loaded")), Vec::new()))
        });
        let doc = wrap(Box::new(Plain(clicks.clone(), "first")), vec![r"\\fs09".into()], from_internet, reopen);
        (doc, asked, clicks)
    }

    fn click_label(doc: &mut Box<dyn Document>, vp: &Viewport, label: &str) {
        let f = doc.view(vp, &FixedMeasure);
        let rect = f
            .items
            .iter()
            .find_map(|i| match i {
                Item::Text { rect, text, .. } if text == label => Some(*rect),
                _ => None,
            })
            .unwrap_or_else(|| panic!("no {label:?} in {:?}", f.texts()));
        doc.click(vp, &FixedMeasure, rect.x + rect.w / 2, rect.y + rect.h / 2);
    }

    #[test]
    fn long_names_keep_their_end() {
        let long = format!(r"\\{}.corp.example.com", "a".repeat(60));
        let shown = short(&long);
        assert_eq!(shown.chars().count(), NAME_MAX);
        assert!(shown.starts_with('…') && shown.ends_with(".corp.example.com"), "{shown}");
        assert_eq!(short(r"\\fs01.corp.local"), r"\\fs01.corp.local");
        let strip = LinkStrip { servers: vec![long.clone(), r"\\fs02".into(), r"\\fs03".into()], ..strip_for_names() };
        assert_eq!(strip.names(), format!("{shown} and 2 more"));
    }

    fn strip_for_names() -> LinkStrip {
        LinkStrip {
            inner: Box::new(Plain(Rc::new(RefCell::new(0)), "x")),
            servers: Vec::new(),
            allowed: Vec::new(),
            from_internet: false,
            reopen: Box::new(|_| Err(String::new())),
            state: State::Note,
            failed: None,
            buttons: Vec::new(),
        }
    }

    #[test]
    fn a_webdav_name_is_loaded_as_that_form() {
        use std::path::Path;
        let first = Check::new(Path::new("/nowhere"), Trusted::default());
        first.resolve(r"\\fs01@ssl@443\x\a.png");
        let asked = first.skipped();
        assert_eq!(asked, vec![r"\\fs01@ssl@443".to_string()]);
        let again = Check::new(Path::new("/nowhere"), Trusted { servers: Vec::new(), this_file: asked });
        assert!(again.resolve(r"\\fs01@ssl@443\x\a.png") == linked::Target::Never);
        assert!(again.skipped().is_empty());
        assert_eq!(again.resolve(r"\\fs01\x\a.png"), linked::Target::Skipped(r"\\fs01".into()));
    }

    #[test]
    fn no_servers_no_strip() {
        let doc = wrap(Box::new(Plain(Rc::new(RefCell::new(0)), "x")), Vec::new(), false, Box::new(|_| Err(String::new())));
        assert_eq!(doc.kind(), "plain");
        let mut doc = doc;
        assert_eq!(doc.view(&Viewport::new(800, 600), &FixedMeasure).texts(), vec!["x"]);
    }

    #[test]
    fn load_asks_once_more_then_reopens_with_the_server() {
        let (mut doc, asked, clicks) = strip(false);
        let vp = Viewport::new(900, 600);
        let texts = doc.view(&vp, &FixedMeasure).texts().join(" | ");
        assert!(texts.contains(r"Pictures on \\fs09 weren't loaded"), "{texts}");
        click_label(&mut doc, &vp, "Load pictures");
        assert!(asked.borrow().is_empty(), "the first click only asks");
        let texts = doc.view(&vp, &FixedMeasure).texts().join(" | ");
        assert!(texts.contains("Load only if you trust"), "{texts}");
        click_label(&mut doc, &vp, "Load anyway");
        assert_eq!(*asked.borrow(), vec![vec![r"\\fs09".to_string()]]);
        assert_eq!(doc.view(&vp, &FixedMeasure).texts(), vec!["loaded"], "the strip goes once nothing is skipped");
        assert_eq!(*clicks.borrow(), 0, "clicks on the strip never reach the document");
    }

    #[test]
    fn cancel_and_hide() {
        let (mut doc, asked, _) = strip(false);
        let vp = Viewport::new(900, 600);
        click_label(&mut doc, &vp, "Load pictures");
        click_label(&mut doc, &vp, "Cancel");
        click_label(&mut doc, &vp, "Hide");
        assert_eq!(doc.view(&vp, &FixedMeasure).texts(), vec!["first"]);
        assert!(asked.borrow().is_empty());
    }

    #[test]
    fn a_file_from_the_internet_has_no_load_button() {
        let (mut doc, _, _) = strip(true);
        let vp = Viewport::new(900, 600);
        let f = doc.view(&vp, &FixedMeasure);
        let texts = f.texts();
        assert!(texts.iter().any(|t| t.contains("came from the Internet")), "{texts:?}");
        assert!(!texts.contains(&"Load pictures"));
        assert!(texts.contains(&"Hide"));
    }

    #[test]
    fn clicks_above_the_strip_reach_the_document() {
        let (mut doc, _, clicks) = strip(false);
        let vp = Viewport::new(900, 600);
        doc.view(&vp, &FixedMeasure);
        doc.click(&vp, &FixedMeasure, 10, 10);
        assert_eq!(*clicks.borrow(), 1);
    }

    #[test]
    fn copying_text_leaves_the_strip_out() {
        let (mut doc, _, _) = strip(false);
        let vp = Viewport { text_only: true, ..Viewport::new(900, 600) };
        assert_eq!(doc.view(&vp, &FixedMeasure).texts(), vec!["first"]);
    }

    /// A strip whose reopen answers as a Viewer in an AppContainer does: the Helper is asking
    /// (question 5), then, asked again after a yes, it loads.
    fn waiting_strip() -> (Box<dyn Document>, Rc<RefCell<u32>>) {
        let calls = Rc::new(RefCell::new(0u32));
        let seen = calls.clone();
        let reopen: Reopen = Box::new(move |_| {
            *seen.borrow_mut() += 1;
            Ok(if *seen.borrow() == 1 { Reopened::Asking(5) } else { Reopened::Loaded(Box::new(Plain(Rc::new(RefCell::new(0)), "loaded")), Vec::new()) })
        });
        (wrap(Box::new(Plain(Rc::new(RefCell::new(0)), "first")), vec![r"\\fs09".into()], false, reopen), calls)
    }

    #[test]
    fn waits_for_the_helper_without_blocking_then_loads_on_yes() {
        let (mut doc, calls) = waiting_strip();
        let vp = Viewport::new(900, 600);
        click_label(&mut doc, &vp, "Load pictures");
        click_label(&mut doc, &vp, "Load anyway");
        let texts = doc.view(&vp, &FixedMeasure).texts().join(" | ");
        assert!(texts.contains("Answer qlite's question"), "{texts}");
        assert!(!doc.servers_answered(4, true), "another question's answer is not this strip's");
        assert_eq!(*calls.borrow(), 1);
        assert!(doc.servers_answered(5, true));
        assert_eq!(*calls.borrow(), 2, "a yes asks again, and the Helper's kept yes loads it");
        assert_eq!(doc.view(&vp, &FixedMeasure).texts(), vec!["loaded"]);
        assert!(!doc.servers_answered(5, true), "answered once only");
    }

    #[test]
    fn a_no_from_the_helper_puts_the_note_back() {
        let (mut doc, calls) = waiting_strip();
        let vp = Viewport::new(900, 600);
        click_label(&mut doc, &vp, "Load pictures");
        click_label(&mut doc, &vp, "Load anyway");
        assert!(doc.servers_answered(5, false));
        assert_eq!(*calls.borrow(), 1, "a no doesn't ask again");
        let texts = doc.view(&vp, &FixedMeasure).texts().join(" | ");
        assert!(texts.contains("weren't loaded") && texts.contains("Load pictures"), "{texts}");
    }
}
