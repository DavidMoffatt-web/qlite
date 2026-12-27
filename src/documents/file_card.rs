//! The File card: shown for anything that cannot be previewed (unknown type, missing,
//! locked or corrupt file, or a file that crashed the last Viewer). It shows the file's
//! name, type, size and date, and the reason there is no preview.

use std::{
    io,
    path::Path,
    time::{SystemTime, UNIX_EPOCH},
};

use crate::{lang::t, tf};
use super::{
    locale::{self, CivilTime},
    theme, Document, Frame, Measure, Rect, Selectable, Size, Steps, TextStyle, Viewport,
};


pub struct FileCard {
    name: String,
    /// "PDF file", "Folder", "File".
    kind: String,
    /// Size and date, when the file could be read: "2.5 KB · 2021-03-04 12:00".
    details: Option<String>,
    reason: String,
}

/// A File card for `path`. `reason` = why it could not be previewed; `None` = unsupported type.
/// A file that cannot be found or read says so, whatever `reason` was given.
pub fn open(path: &Path, reason: Option<&str>) -> Box<dyn Document> {
    let meta = crate::documents::file_access::metadata(path);
    let reason = match (&meta, reason) {
        (Err(e), _) => io_reason(e),
        (Ok(_), Some(r)) => r.to_string(),
        (Ok(m), None) if m.is_dir() => t("No preview for folders").to_string(),
        (Ok(_), None) => match path.extension() {
            Some(e) => tf!("No preview for .{type} files", type = e.to_string_lossy()),
            None => t("No preview for this file type").to_string(),
        },
    };
    card(path, meta.ok(), reason)
}

/// The card a fresh Viewer shows for the file the previous Viewer died on, without
/// opening that file again.
pub fn couldnt_preview(path: &Path) -> Box<dyn Document> {
    card(path, crate::documents::file_access::metadata(path).ok(), t("This file couldn't be previewed: the Viewer stopped while opening it").to_string())
}

/// The card a Viewer shows instead of `path` when only the AppContainer may open files and it
/// can't start, for the reason `why`. The file isn't read.
pub fn refused(path: &Path, why: &str) -> Box<dyn Document> {
    card(path, None, refused_text(why))
}

/// What [`refused`] says.
pub fn refused_text(why: &str) -> String {
    let why = why.trim().trim_end_matches('.');
    if why.is_empty() {
        t("Not opened: only the AppContainer sandbox may open files here, and it couldn't start.").to_string()
    } else {
        tf!("Not opened: only the AppContainer sandbox may open files here, and it couldn't start: {why}.", why)
    }
}

/// The card for a file that isn't on disk to look at (one inside an archive that couldn't
/// be copied out), saying why.
pub fn not_on_disk(path: &Path, reason: &str) -> Box<dyn Document> {
    card(path, None, reason.to_string())
}

/// The card a pinned window shows when its file is renamed, moved or deleted while pinned.
pub fn moved_or_deleted(path: &Path) -> Box<dyn Document> {
    card(path, None, t("This file was moved or deleted").to_string())
}

fn card(path: &Path, meta: Option<std::fs::Metadata>, reason: String) -> Box<dyn Document> {
    let name = path
        .file_name()
        .map(|n| n.to_string_lossy().into_owned())
        .unwrap_or_else(|| path.display().to_string());
    let is_dir = meta.as_ref().is_some_and(|m| m.is_dir());
    let kind = if is_dir {
        t("Folder").to_string()
    } else {
        match path.extension() {
            Some(e) => tf!("{type} file", type = e.to_string_lossy().to_uppercase()),
            None => t("File").to_string(),
        }
    };
    let details = meta.map(|m| {
        let mut parts = Vec::new();
        if !m.is_dir() {
            parts.push(size_text(m.len()));
        }
        if let Ok(t) = m.modified() {
            parts.push(date_text(t));
        }
        parts.join("  \u{b7}  ")
    });
    Box::new(FileCard { name, kind, details: details.filter(|d| !d.is_empty()), reason })
}

fn io_reason(e: &io::Error) -> String {
    match e.kind() {
        io::ErrorKind::NotFound => t("This file can't be found: it may have been moved or deleted").to_string(),
        io::ErrorKind::PermissionDenied => t("This file can't be read: you don't have permission").to_string(),
        _ => tf!("This file can't be read: {error}", error = e),
    }
}

pub fn size_text(n: u64) -> String {
    const KB: f64 = 1024.0;
    match n {
        1 => t("1 byte").to_string(),
        n if n < 1024 => tf!("{n} bytes", n),
        n if (n as f64) < KB * KB => format!("{:.1} KB", n as f64 / KB),
        n if (n as f64) < KB * KB * KB => format!("{:.1} MB", n as f64 / (KB * KB)),
        n => format!("{:.1} GB", n as f64 / (KB * KB * KB)),
    }
}

/// "YYYY-MM-DD HH:MM", in local time (UTC until the Windows side installs its clock).
pub(super) fn date_text(t: SystemTime) -> String {
    let secs = match t.duration_since(UNIX_EPOCH) {
        Ok(d) => d.as_secs() as i64,
        Err(e) => -(e.duration().as_secs() as i64),
    };
    date_text_civil(civil(secs))
}

/// [`date_text`] for a UTC date and time.
pub(super) fn date_text_civil(utc: CivilTime) -> String {
    let CivilTime { year, month, day, hour, minute } = (locale::get().local_time)(utc);
    format!("{year:04}-{month:02}-{day:02} {hour:02}:{minute:02}")
}

/// The UTC date and time for seconds since 1970 (Howard Hinnant's algorithm).
pub(super) fn civil(secs: i64) -> CivilTime {
    let days = secs.div_euclid(86_400);
    let rem = secs.rem_euclid(86_400);
    let z = days + 719_468;
    let era = z.div_euclid(146_097);
    let doe = z.rem_euclid(146_097);
    let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let day = (doy - (153 * mp + 2) / 5 + 1) as u32;
    let month = if mp < 10 { mp + 3 } else { mp - 9 } as u32;
    let year = yoe + era * 400 + i64::from(month <= 2);
    CivilTime { year, month, day, hour: (rem / 3600) as u32, minute: (rem % 3600 / 60) as u32 }
}

impl Document for FileCard {
    fn selectable(&mut self) -> Selectable<'_> {
        Selectable::Nothing
    }

    fn kind(&self) -> &'static str {
        "file-card"
    }

    fn view(&mut self, vp: &Viewport, m: &dyn Measure) -> Frame {
        let colors = theme::surround();
        let mut f = Frame::new(colors.bg, Size { width: vp.width, height: vp.height }, Steps::for_viewport(vp));
        let title = TextStyle { bold: true, ..TextStyle::sized(vp.px(16)) }.colored(colors.title);
        let body = TextStyle::sized(vp.px(12)).colored(colors.soft);
        let (x, w) = (vp.px(16), (vp.width - 2 * vp.px(16)).max(0));
        let mut y = vp.px(16);
        let lh = m.line_height(&title);
        f.text(Rect::new(x, y, w, lh), self.name.clone(), title);
        y += lh + vp.px(6);
        let bh = m.line_height(&body);
        let lines = [Some(&self.kind), self.details.as_ref()];
        for line in lines.into_iter().flatten() {
            f.text(Rect::new(x, y, w, bh), line.clone(), body);
            y += bh + vp.px(2);
        }
        y += vp.px(10);
        f.text(Rect::new(x, y, w, bh), self.reason.clone(), body);
        f
    }
}
