//! The shown file: the file a Preview is on, its document, and whether it is pinned.
//!
//! The Viewer turns window messages into calls here and does the Windows side itself (the
//! Viewer mutex, telling the Helper, watching the file, timers, raising the window). This
//! module owns the rules: what a swap, a reload, a pin and an unpin do to the document, and
//! what a pinned window ignores.
//!
//! Every open goes through [`ShownFile::open_doc`], so the copy-vs-map choice comes from one
//! place: a pinned window reads files of up to [`documents::COPY_LIMIT`] into memory, so the
//! user's editor can still save them in place.

use std::path::{Path, PathBuf};

use crate::{
    documents::{self, file_card, Document, OpenContext},
    handover::{self, Unpin},
    preview::Preview,
    settings::Settings,
};

pub struct ShownFile {
    preview: Preview,
    path: PathBuf,
    title: String,
    ctx: OpenContext,
    pinned: bool,
    /// Files shown in this Preview so far.
    previews: u32,
    /// The file wasn't opened (`[security] container_only`), for this reason: this Viewer
    /// never reads it, or any other file. No reload, hand-over, Show all or pinning.
    refused: Option<String>,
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
        shown.preview.set_pinned(None);
        shown
    }

    /// True if this Viewer shows a refusal and opens no file.
    pub fn is_refused(&self) -> bool {
        self.refused.is_some()
    }

    fn showing(path: &Path, ctx: OpenContext, doc: Box<dyn Document>) -> Self {
        ShownFile {
            preview: {
                let mut p = Preview::new(doc);
                p.set_pinned(Some(false));
                p
            },
            path: path.to_path_buf(),
            title: title_of(path),
            ctx,
            pinned: false,
            previews: 1,
            refused: None,
        }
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
            Some(path) => format!("{} (in {})", path.rsplit(['/', '\\']).next().unwrap_or(path), self.title),
            None => self.title.clone(),
        }
    }

    /// The saved Fill/Fit and wheel choices for the document in front. Called when a file is
    /// opened or swapped in, and when a click opened one from an archive.
    pub fn apply_view_settings(&mut self, settings: &Settings) {
        if let Some(key) = self.preview.document().view_key() {
            self.preview.set_mode(settings.view_mode(key));
            self.preview.set_page_wheel(settings.wheel_turns_pages(key));
        }
    }

    /// The window's title bar text.
    pub fn window_title(&self) -> String {
        let pin = if self.pinned { "Pinned: " } else { "" };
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
        self.previews += 1;
        self.title = title_of(path);
        self.path = path.to_path_buf();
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
        let tab = documents::active_tab(self.preview.document());
        let inside = self.preview.document_mut().take_inside();
        let inside = if changed { inside.map(|k| k.again()) } else { inside };
        // Dropped first: a reload never holds two copies of the document at once.
        self.preview.reload(file_card::open(&self.path, Some("Reloading")));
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
        if self.pinned || self.refused.is_some() || !handover::pin_allowed(others_pinned) {
            return Pin::Refused;
        }
        self.pinned = true;
        self.preview.set_pinned(Some(true));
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
            self.preview.set_pinned(Some(false));
            self.ctx.copy_files = false;
        }
        what
    }

    /// The live Preview's Viewer may wait hidden for the next file; a pinned window never does.
    pub fn lingers(&self) -> bool {
        !self.pinned && self.refused.is_none()
    }

    /// The Preview closed but the Viewer waits: the document is let go (a small card stands in
    /// for it) so only the window's own memory stays.
    pub fn retire(&mut self) {
        if self.refused.is_some() {
            return;
        }
        self.preview.reload(file_card::open(&self.path, None));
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

    /// Only the live Preview's place is remembered; a pinned window's isn't.
    pub fn remembers_place(&self) -> bool {
        !self.pinned
    }
}

fn title_of(path: &Path) -> String {
    path.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default()
}
