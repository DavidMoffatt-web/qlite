//! The shown file: the file a Preview is on, its document, and whether it is pinned.
//!
//! The Viewer turns window messages into calls here and does the Windows side itself (the
//! Viewer mutex, telling the Helper, watching the file, timers, raising the window). This
//! module owns the rules: what a swap, a reload, a pin and an unpin do to the document, and
//! what a pinned window ignores. It also holds the settings the Preview goes by, and when a
//! change to each takes effect ([`ShownFile::apply_settings`]), and owns who holds the
//! window's frame ([`Frame`]): the Preview itself, another program's `--host` frame, or a
//! bench run, and what a file handed over does to it ([`ShownFile::arrive`]).
//!
//! Every open goes through [`ShownFile::open_doc`], so the copy-vs-map choice comes from one
//! place: a pinned window reads files of up to [`documents::COPY_LIMIT`] into memory, so the
//! user's editor can still save them in place.

use std::path::{Path, PathBuf};

use crate::lang::t;
use crate::tf;
use crate::{
    documents::{self, file_card, shield::Protection, Document, OpenContext, ViewMode},
    handover::{self, How, Unpin},
    host_frame::HostSpec,
    preview::Preview,
    settings::{Settings, WindowRect},
};

/// Who holds the window's frame.
#[derive(Debug)]
enum Frame {
    /// An ordinary Preview: its own title bar, place and Pin button.
    Own,
    /// Another program's frame (`--host`).
    Hosted {
        spec: HostSpec,
        /// Where the window was before the host moved it.
        before: WindowRect,
    },
    /// A bench run: it is never pinned, never waits and remembers nothing.
    Bench,
}

/// What a file handed to this Preview does ([`ShownFile::arrive`]).
#[derive(Debug, PartialEq, Eq)]
pub enum Arrival {
    /// This window takes no file (pinned, or showing a refusal): the sender opens its own.
    Refuse,
    /// Taken, and nothing changes (a switch while no Preview is open).
    Ignore,
    /// It shows that file already: the Preview closes.
    Close,
    /// Shown, after this happens to the frame.
    Show(FrameChange),
}

#[derive(Debug, PartialEq, Eq)]
pub enum FrameChange {
    Stay,
    /// Into this host's frame ([`ShownFile::enter_host`]).
    Enter(HostSpec),
    /// Out of the host's frame: an ordinary Preview again ([`ShownFile::leave_host`]).
    Leave,
}

/// A host's frame the Preview has left.
#[derive(Debug, PartialEq, Eq)]
pub struct Left {
    /// The host's `closed` event, to set now.
    pub closed: Option<String>,
    /// Where the window was before.
    pub before: WindowRect,
}

pub struct ShownFile {
    preview: Preview,
    path: PathBuf,
    title: String,
    ctx: OpenContext,
    /// The settings this Preview goes by, kept current by the Helper.
    settings: Settings,
    /// They changed since the file on show was opened: a reload takes the new view settings.
    settings_changed: bool,
    /// How this Viewer is protected, for the shield when the settings ask for it. None: no
    /// shield either way (a bench run, a refusal).
    protection: Option<Protection>,
    pinned: bool,
    /// Files shown in this Preview so far.
    previews: u32,
    /// The file wasn't opened (`[security] container_only`), for this reason: this Viewer
    /// never reads it, or any other file. No reload, hand-over, Show all or pinning.
    refused: Option<String>,
    frame: Frame,
    /// The Preview was closed and its Viewer waits, hidden and empty, for the next file.
    waiting: bool,
}

/// What pinning did.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Pin {
    /// [`handover::MAX_PINNED`] windows are pinned already: nothing changed.
    Refused,
    /// Pinned. `reloaded`: the file was mapped, so it was opened again as a copy (the window
    /// repaints, at the same position).
    Pinned { reloaded: bool },
}

impl ShownFile {
    /// A volume the user set on the shown media preview since the last call, for the window
    /// to save. The next file this Preview opens, and a reload, play at it.
    pub fn take_volume(&mut self) -> Option<u8> {
        let volume = self.preview.take_volume()?;
        self.ctx.volume = volume;
        self.settings.volume = volume;
        Some(volume)
    }

    /// Opens `path` for a new Preview. `failed`: the last Viewer died on this file, so show a
    /// card saying so instead of trying it again.
    pub fn open(path: &Path, ctx: OpenContext, failed: bool) -> Self {
        let mut ctx = ctx;
        ctx.copy_files = false;
        let doc = if failed { file_card::couldnt_preview(path) } else { Self::open_doc(path, &ctx) };
        Self::showing(path, ctx, doc)
    }

    /// A new Preview for `path` that doesn't open it: `[security] container_only` is on and
    /// the AppContainer can't start, for the reason `why`.
    pub fn refused(path: &Path, ctx: OpenContext, why: &str) -> Self {
        let mut ctx = ctx;
        ctx.copy_files = false;
        let mut shown = Self::showing(path, ctx, file_card::refused(path, why));
        shown.refused = Some(why.to_string());
        shown.show_pin();
        shown
    }

    /// True if this Viewer shows a refusal and opens no file.
    pub fn is_refused(&self) -> bool {
        self.refused.is_some()
    }

    fn showing(path: &Path, ctx: OpenContext, doc: Box<dyn Document>) -> Self {
        let mut shown = ShownFile {
            preview: Preview::new(doc),
            path: path.to_path_buf(),
            title: title_of(path),
            ctx,
            settings: Settings::default(),
            settings_changed: false,
            protection: None,
            pinned: false,
            previews: 1,
            refused: None,
            frame: Frame::Own,
            waiting: false,
        };
        shown.show_pin();
        shown
    }

    /// Makes this a bench run's Preview.
    pub fn set_bench(&mut self) {
        self.frame = Frame::Bench;
        self.show_pin();
    }

    /// Whether P or the window menu may pin or unpin this window: a hosted Preview belongs to
    /// its host's frame.
    pub fn can_pin(&self) -> bool {
        matches!(self.frame, Frame::Own) && self.refused.is_none()
    }

    /// The Pin button follows from the rest: called after anything it depends on changes.
    fn show_pin(&mut self) {
        let pin = self.can_pin().then_some(self.pinned);
        self.preview.set_pinned(pin);
    }

    /// The host whose frame the Preview is in.
    pub fn host(&self) -> Option<&HostSpec> {
        match &self.frame {
            Frame::Hosted { spec, .. } => Some(spec),
            _ => None,
        }
    }

    /// The settings this Viewer started with (the [`OpenContext`] it opened its file with came
    /// from them), and how it is protected.
    pub fn with_settings(mut self, settings: Settings, protection: Option<Protection>) -> Self {
        self.settings = settings;
        self.protection = protection;
        self.show_shield();
        self.apply_view_settings();
        self
    }

    pub fn settings(&self) -> &Settings {
        &self.settings
    }

    /// The settings changed while this Preview was running. True when the window must repaint.
    ///
    /// At once: the theme and the preview key (the window's to apply), the shield, and whether
    /// the wheel turns pages; none of them moves what is on screen. From the next open (another
    /// file, one opened from the archive on show, or this one again by F5, a pinned window's
    /// save or "Show all"): everything else.
    /// Whether and how the Viewer is sandboxed is fixed when it starts.
    pub fn apply_settings(&mut self, settings: Settings) -> bool {
        let shield = self.settings.shield;
        self.settings = Settings { window: self.settings.window, ..settings };
        self.settings_changed = true;
        // What isn't a setting stays as this Preview has it. Nothing reads these before the
        // next open, which may be of a file inside the archive on show.
        self.settings.refresh(&mut self.ctx);
        self.preview.document_mut().settings_changed(&self.settings);
        self.show_shield();
        self.set_page_wheel();
        self.settings.shield != shield
    }

    fn show_shield(&mut self) {
        let protection = self.protection.clone().filter(|_| self.settings.shield);
        self.preview.set_protection(protection);
    }

    fn set_page_wheel(&mut self) {
        let on = self.preview.document().view_key().is_some_and(|key| self.settings.wheel_turns_pages(key));
        self.preview.set_page_wheel(on);
    }

    /// The saved Fill/Fit, line wrap, wheel and thumbnail choices, for the document in front: called when
    /// a file is opened or swapped in, and when a click opened one from an archive.
    pub fn apply_view_settings(&mut self) {
        if let Some(key) = self.preview.document().view_key() {
            self.preview.set_mode(self.settings.view_mode(key));
        }
        self.preview.set_wrap(self.settings.wrap);
        self.set_page_wheel();
        self.preview.set_thumbnails(self.settings.thumbnails);
    }

    /// The user switched line wrap in this Preview: the next file it opens goes by it.
    pub fn note_wrap(&mut self, on: bool) {
        self.settings.wrap = on;
    }

    /// The user chose Fill or Fit in this Preview: the next file it opens goes by it.
    pub fn note_view(&mut self, key: &'static str, mode: ViewMode) {
        self.settings.set_view_mode(key, mode);
    }

    /// T: shows or hides the page thumbnails. The new choice, to save, when the document has
    /// pages; `None` for other documents (nothing changes).
    pub fn toggle_thumbnails(&mut self) -> Option<bool> {
        let on = self.preview.toggle_thumbnails()?;
        self.settings.thumbnails = on;
        Some(on)
    }

    /// A hosted Preview keeps the host's theme; any other follows the user's.
    pub fn follows_theme(&self) -> bool {
        self.host().is_none()
    }

    /// What `path`, handed over as `how` with a `--host` spec or none, does to this Preview. Decides only: the window
    /// carries it out, then calls [`swap`](Self::swap).
    pub fn arrive(&self, how: How, path: &Path, spec: Option<HostSpec>) -> Arrival {
        if self.pinned || self.refused.is_some() {
            return Arrival::Refuse;
        }
        let leave = if self.host().is_some() { FrameChange::Leave } else { FrameChange::Stay };
        match how {
            // A host asks for the file in its frame: only a Preview in a frame shows that.
            How::Toggle if !self.waiting && handover::same_file(&self.path, path) && (spec.is_none() || self.host().is_some()) => Arrival::Close,
            How::Switch if self.waiting => Arrival::Ignore,
            // A switch keeps the frame unless it brings a new spec.
            How::Switch => Arrival::Show(spec.map_or(FrameChange::Stay, FrameChange::Enter)),
            // Explorer's Space on another file must not land in the host's frame.
            How::Show | How::Toggle => Arrival::Show(spec.map_or(leave, FrameChange::Enter)),
        }
    }

    /// The Preview goes into a host's frame from `place`. Returns the `closed` event of another
    /// host it was in until now, to set.
    pub fn enter_host(&mut self, spec: HostSpec, place: WindowRect) -> Option<String> {
        let (before, closed) = match std::mem::replace(&mut self.frame, Frame::Own) {
            Frame::Hosted { spec: old, before } => (before, old.closed.filter(|c| spec.closed.as_ref() != Some(c))),
            _ => (place, None),
        };
        self.frame = Frame::Hosted { spec, before };
        self.show_pin();
        closed
    }

    /// The Preview leaves the host's frame: closed, or on to a file of the user's own. None if
    /// it is in none, so a host hears `closed` once.
    pub fn leave_host(&mut self) -> Option<Left> {
        self.host()?;
        let Frame::Hosted { spec, before } = std::mem::replace(&mut self.frame, Frame::Own) else { return None };
        self.show_pin();
        Some(Left { closed: spec.closed, before })
    }

    fn open_doc(path: &Path, ctx: &OpenContext) -> Box<dyn Document> {
        ctx.mapped.set(false);
        documents::open(path, ctx)
    }

    pub fn preview(&self) -> &Preview {
        &self.preview
    }

    pub fn preview_mut(&mut self) -> &mut Preview {
        &mut self.preview
    }

    pub fn path(&self) -> &Path {
        &self.path
    }

    /// The file's name, or for a file open from an archive "deck.pptx (in bundle.zip)".
    pub fn title(&self) -> String {
        match self.preview.document().inside_path().last() {
            Some(path) => tf!("{file} (in {archive})", file = path.rsplit(['/', '\\']).next().unwrap_or(path), archive = self.title),
            None => self.title.clone(),
        }
    }

    /// The window's title bar text.
    pub fn window_title(&self) -> String {
        let pin = if self.pinned { t("Pinned: ") } else { "" };
        format!("{pin}{} - qlite", self.title())
    }

    pub fn pinned(&self) -> bool {
        self.pinned
    }

    pub fn previews(&self) -> u32 {
        self.previews
    }

    /// A hand-over: shows `path` instead, at the top. A pinned window keeps its file and
    /// returns false.
    pub fn swap(&mut self, path: &Path) -> bool {
        if self.pinned || self.refused.is_some() {
            return false;
        }
        // "Show all" lasts for one file: the next opens capped again.
        self.ctx.show_all = false;
        let doc = Self::open_doc(path, &self.ctx);
        self.preview.swap(doc);
        self.settings_changed = false;
        self.apply_view_settings();
        self.previews += 1;
        self.title = title_of(path);
        self.path = path.to_path_buf();
        self.waiting = false;
        true
    }

    /// Opens the file again, keeping the scroll position and zoom (F5, or a pinned window's file
    /// was saved). A file that is gone shows a card saying it was moved or deleted.
    /// A workbook stays on the sheet it was on: the sheet of the same name, or else the same
    /// place in the list.
    ///
    /// A file open from an archive stays open: it is read again from the archive as it is now.
    pub fn reload(&mut self) {
        self.reopen(true);
    }

    /// [`reload`](Self::reload), or with `changed` off only a new hold on a file that is as it
    /// was: a file open from inside it is then kept as it is, a playing video with it.
    fn reopen(&mut self, changed: bool) {
        if self.refused.is_some() {
            return;
        }
        if changed && self.settings_changed {
            // Asked of the document on show: it knows which line is at the top.
            self.preview.follow_wrap(self.settings.wrap);
        }
        let tab = documents::active_tab(self.preview.document());
        let inside = self.preview.document_mut().take_inside();
        let inside = if changed { inside.map(|k| k.again()) } else { inside };
        // Dropped first: a reload never holds two copies of the document at once.
        self.preview.reload(file_card::open(&self.path, Some(t("Reloading"))));
        let mut doc = if documents::file_access::exists(&self.path) {
            Self::open_doc(&self.path, &self.ctx)
        } else {
            self.ctx.mapped.set(false);
            file_card::moved_or_deleted(&self.path)
        };
        if let Some(inside) = inside {
            doc.put_inside(inside);
        }
        if let Some((name, index)) = tab {
            documents::restore_tab(doc.as_mut(), &name, index);
        }
        self.preview.reload(doc);
        if changed && std::mem::take(&mut self.settings_changed) {
            if let Some(key) = self.preview.document().view_key() {
                self.preview.follow_mode(self.settings.view_mode(key));
            }
            self.set_page_wheel();
            self.preview.set_thumbnails(self.settings.thumbnails);
        }
    }

    /// "Show all" on a preview that stopped at a cap: opens the file again, keeping the scroll
    /// position and the sheet, with [`OpenContext::show_all`] set. It lasts until the Preview
    /// moves to another file (a reload of this one keeps it).
    pub fn show_all(&mut self) {
        self.ctx.show_all = true;
        self.reload();
    }

    /// True if this Preview shows all of its file ("Show all" was chosen on it).
    pub fn shows_all(&self) -> bool {
        self.ctx.show_all
    }

    /// P or Pin in the window menu, given how many other windows are pinned. From now on
    /// files are copied, not mapped; a file mapped now is opened again that way.
    pub fn pin(&mut self, others_pinned: usize) -> Pin {
        if self.pinned || !self.can_pin() || !handover::pin_allowed(others_pinned) {
            return Pin::Refused;
        }
        self.pinned = true;
        self.show_pin();
        self.ctx.copy_files = true;
        let reloaded = self.ctx.mapped.get();
        if reloaded {
            self.reopen(false);
        }
        Pin::Pinned { reloaded }
    }

    /// Unpinning, given whether a live Preview is open (or opening). On [`Unpin::Close`] the
    /// window is to close and nothing changes here; on [`Unpin::BecomeLive`] this is the live
    /// Preview again, keeping its file until the next hand-over. The document already open
    /// stays a copy; files opened after this are mapped.
    pub fn unpin(&mut self, live_open: bool) -> Unpin {
        let what = handover::unpin(live_open);
        if what == Unpin::BecomeLive {
            self.pinned = false;
            self.show_pin();
            self.ctx.copy_files = false;
        }
        what
    }

    /// The live Preview's Viewer may wait hidden for the next file; a pinned window never does.
    pub fn lingers(&self) -> bool {
        !self.pinned && self.refused.is_none() && !matches!(self.frame, Frame::Bench)
    }

    /// The Preview is closed and its Viewer waits for the next file.
    pub fn waiting(&self) -> bool {
        self.waiting
    }

    /// The Preview closed but the Viewer waits: the document is let go (a small card stands in
    /// for it) so only the window's own memory stays.
    pub fn retire(&mut self) {
        if self.refused.is_some() {
            return;
        }
        self.preview.reload(file_card::open(&self.path, None));
        self.waiting = true;
    }

    /// Space closes the live Preview; a pinned window stays open (Esc or the close box close it).
    pub fn closes_on_space(&self) -> bool {
        !self.pinned
    }

    /// The Helper asks pinned windows whether they show `path` before starting a Preview for it.
    pub fn shows_pinned(&self, path: &Path) -> bool {
        self.pinned && handover::same_file(&self.path, path)
    }

    /// The file changed on disk: a pinned window reloads it once the writes settle.
    pub fn reloads_on_change(&self) -> bool {
        self.pinned
    }

    /// A pinned window hands its pages back to Windows when the user leaves it.
    pub fn trims_when_inactive(&self) -> bool {
        self.pinned
    }

    /// Only the live Preview's place is remembered; a pinned window's or a host's isn't.
    pub fn remembers_place(&self) -> bool {
        !self.pinned && matches!(self.frame, Frame::Own)
    }
}

fn title_of(path: &Path) -> String {
    path.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default()
}
